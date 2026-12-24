//! Message, reaction, and edit-history queries and mutations.

use diesel::{
    prelude::*,
    sql_types::{BigInt, Binary, Bool, Nullable, Text},
};

use super::{
    CONTENT_KEEP_EDITED, CONTENT_REPLACE, ChatStore, EditOutcome, Message, MessageEdit,
    MessageFilter, MessageWithReactions, Reaction, UPSERT_MESSAGE, clamp_limit,
    delete_message_rows, find_message, like_pattern, message_edits, message_reactions, messages,
    upsert_message,
};

impl ChatStore {
    /// Create or update a message (GOWA `StoreMessage`). Empty
    /// `context_metadata` keeps any stored reply context.
    pub async fn store_message(&self, message: Message) -> anyhow::Result<()> {
        let now = crate::device::now();
        let sent_by = message.is_from_me.then(|| message.device_id.clone());
        self.db
            .run(move |c| upsert_message(c, &message, CONTENT_REPLACE, now))
            .await?;
        if let Some(device) = sent_by {
            self.note_outgoing(&device);
        }
        Ok(())
    }

    /// Store a message this account sent, without undoing an edit that was
    /// stored first (GOWA `storeSentMessagePreservingEdits`).
    pub async fn store_sent_message(&self, message: Message) -> anyhow::Result<()> {
        let now = crate::device::now();
        self.db
            .run(move |c| upsert_message(c, &message, CONTENT_KEEP_EDITED, now))
            .await?;
        Ok(())
    }

    /// One transaction for a history-sync batch (GOWA `StoreMessagesBatch`).
    pub async fn store_messages(&self, batch: Vec<Message>) -> anyhow::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let now = crate::device::now();
        let senders: std::collections::BTreeSet<String> = batch
            .iter()
            .filter(|m| m.is_from_me)
            .map(|m| m.device_id.clone())
            .collect();
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    for m in &batch {
                        upsert_message(c, m, CONTENT_REPLACE, now)?;
                    }
                    Ok(())
                })
            })
            .await?;
        for device in senders {
            self.note_outgoing(&device);
        }
        Ok(())
    }

    /// Device-scoped lookup by id (GOWA `GetMessageByIDAndDevice`).
    pub async fn get_message(&self, device: &str, id: &str) -> anyhow::Result<Option<Message>> {
        let (device, id) = (device.to_owned(), id.to_owned());
        self.db
            .run(move |c| {
                messages::table
                    .filter(messages::device_id.eq(device))
                    .filter(messages::id.eq(id))
                    .select(Message::as_select())
                    .first(c)
                    .optional()
            })
            .await
    }

    /// GOWA `GetMessageByIDChatAndDevice`.
    pub async fn get_message_in_chat(
        &self,
        device: &str,
        chat: &str,
        id: &str,
    ) -> anyhow::Result<Option<Message>> {
        let (device, chat, id) = (device.to_owned(), chat.to_owned(), id.to_owned());
        self.db
            .run(move |c| find_message(c, &device, &chat, &id))
            .await
    }

    /// GOWA `DeleteMessageByDevice` (reactions and edits go with it).
    pub async fn delete_message(&self, device: &str, chat: &str, id: &str) -> anyhow::Result<()> {
        let (device, chat, id) = (device.to_owned(), chat.to_owned(), id.to_owned());
        self.db
            .run(move |c| c.transaction(|c| delete_message_rows(c, &device, &chat, &id)))
            .await?;
        Ok(())
    }

    fn message_query(
        filter: &MessageFilter,
    ) -> messages::BoxedQuery<'static, diesel::sqlite::Sqlite> {
        let mut q = messages::table
            .filter(messages::chat_jid.eq(filter.chat_jid.clone()))
            .filter(messages::device_id.eq(filter.device_id.clone()))
            .into_boxed();
        if let Some(start) = filter.start_time {
            q = q.filter(messages::timestamp.ge(start));
        }
        if let Some(end) = filter.end_time {
            q = q.filter(messages::timestamp.le(end));
        }
        if filter.media_only {
            q = q.filter(messages::media_type.ne_all(["", "call"]));
        }
        if let Some(from_me) = filter.is_from_me {
            q = q.filter(messages::is_from_me.eq(from_me));
        }
        q
    }

    /// GOWA `GetMessages`: newest first, with reactions.
    pub async fn list_messages(
        &self,
        filter: MessageFilter,
    ) -> anyhow::Result<Vec<MessageWithReactions>> {
        anyhow::ensure!(
            !filter.device_id.is_empty(),
            "device_id is required for message queries (data isolation)"
        );
        self.db
            .run(move |c| {
                let mut q = Self::message_query(&filter)
                    .order(messages::timestamp.desc())
                    .select(Message::as_select());
                if filter.limit > 0 {
                    q = q.limit(clamp_limit(filter.limit));
                    if filter.offset > 0 {
                        q = q.offset(filter.offset);
                    }
                }
                let rows = q.load(c)?;
                with_reactions(c, &filter.device_id, &filter.chat_jid, rows)
            })
            .await
    }

    /// Count for the same filter as [`list_messages`](Self::list_messages).
    pub async fn count_messages(&self, filter: MessageFilter) -> anyhow::Result<i64> {
        self.db
            .run(move |c| Self::message_query(&filter).count().get_result(c))
            .await
    }

    /// GOWA `SearchMessages`: case-insensitive substring of the content.
    pub async fn search_messages(
        &self,
        device: &str,
        chat: &str,
        text: &str,
        limit: i64,
    ) -> anyhow::Result<Vec<MessageWithReactions>> {
        anyhow::ensure!(
            !device.is_empty(),
            "device_id is required for message search (data isolation)"
        );
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (device, chat) = (device.to_owned(), chat.to_owned());
        let pattern = like_pattern(&text.to_lowercase());
        self.db
            .run(move |c| {
                let mut q = messages::table
                    .filter(messages::chat_jid.eq(&chat))
                    .filter(messages::device_id.eq(&device))
                    .filter(
                        diesel::dsl::sql::<Text>("LOWER(content)")
                            .like(pattern)
                            .escape('\\'),
                    )
                    .order(messages::timestamp.desc())
                    .select(Message::as_select())
                    .into_boxed();
                if limit > 0 {
                    q = q.limit(clamp_limit(limit));
                }
                let rows = q.load(c)?;
                with_reactions(c, &device, &chat, rows)
            })
            .await
    }

    // ---- reactions ----

    /// Create, update, or (empty emoji) remove a reaction (GOWA `StoreReaction`).
    /// Returns the emoji it removed.
    pub async fn store_reaction(&self, mut reaction: Reaction) -> anyhow::Result<Option<String>> {
        let now = crate::device::now();
        self.db
            .run(move |c| {
                let key = message_reactions::table.find((
                    reaction.message_id.clone(),
                    reaction.reactor_jid.clone(),
                    reaction.device_id.clone(),
                ));
                if reaction.emoji.is_empty() {
                    let removed = key
                        .clone()
                        .select(message_reactions::emoji)
                        .first::<String>(c)
                        .optional()?;
                    diesel::delete(key).execute(c)?;
                    return Ok(removed);
                }
                reaction.created_at = now;
                reaction.updated_at = now;
                diesel::insert_into(message_reactions::table)
                    .values(&reaction)
                    .on_conflict((
                        message_reactions::message_id,
                        message_reactions::reactor_jid,
                        message_reactions::device_id,
                    ))
                    .do_update()
                    .set((
                        message_reactions::chat_jid.eq(&reaction.chat_jid),
                        message_reactions::emoji.eq(&reaction.emoji),
                        message_reactions::is_from_me.eq(reaction.is_from_me),
                        message_reactions::reaction_timestamp.eq(reaction.reaction_timestamp),
                        message_reactions::updated_at.eq(now),
                    ))
                    .execute(c)?;
                Ok(None)
            })
            .await
    }

    // ---- edits ----

    /// Apply an edit and record it in the history (GOWA `storeEditedMessage`).
    ///
    /// `stub` is the row to create when the original is not stored; only
    /// edits from this account may create one. A stored original is only
    /// updated when `authorized(original)` holds.
    pub async fn apply_edit(
        &self,
        edit: MessageEdit,
        new_context: String,
        stub: Option<Message>,
        authorized: impl FnOnce(&Message) -> bool + Send + 'static,
    ) -> anyhow::Result<EditOutcome> {
        let now = crate::device::now();
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    let mut edit = edit;
                    let existing = find_message(
                        c,
                        &edit.device_id,
                        &edit.chat_jid,
                        &edit.original_message_id,
                    )?;
                    match existing {
                        Some(original) => {
                            if !authorized(&original) {
                                return Ok(EditOutcome::Rejected);
                            }
                            edit.previous_content = original.content.clone();
                            diesel::sql_query(
                                "UPDATE messages SET content = ?,
                                    context_metadata = COALESCE(NULLIF(?, ''), context_metadata, ''),
                                    updated_at = ?
                                 WHERE id = ? AND chat_jid = ? AND device_id = ?",
                            )
                            .bind::<Text, _>(&edit.new_content)
                            .bind::<Text, _>(&new_context)
                            .bind::<BigInt, _>(now)
                            .bind::<Text, _>(&edit.original_message_id)
                            .bind::<Text, _>(&edit.chat_jid)
                            .bind::<Text, _>(&edit.device_id)
                            .execute(c)?;
                        }
                        None => {
                            let Some(mut stub) = stub else {
                                return Ok(EditOutcome::Rejected);
                            };
                            stub.context_metadata = new_context;
                            // Unlike a replay, the stub is written even when
                            // empty so the edit row has a parent.
                            diesel::sql_query(UPSERT_MESSAGE.replace("CONTENT_RULE", CONTENT_REPLACE))
                                .bind::<Text, _>(&stub.id)
                                .bind::<Text, _>(&stub.chat_jid)
                                .bind::<Text, _>(&stub.device_id)
                                .bind::<Text, _>(&stub.sender)
                                .bind::<Text, _>(&stub.content)
                                .bind::<BigInt, _>(stub.timestamp)
                                .bind::<Bool, _>(stub.is_from_me)
                                .bind::<Text, _>(&stub.media_type)
                                .bind::<Text, _>(&stub.call_metadata)
                                .bind::<Text, _>(&stub.filename)
                                .bind::<Text, _>(&stub.url)
                                .bind::<Text, _>(&stub.direct_path)
                                .bind::<Nullable<Binary>, _>(&stub.media_key)
                                .bind::<Nullable<Binary>, _>(&stub.file_sha256)
                                .bind::<Nullable<Binary>, _>(&stub.file_enc_sha256)
                                .bind::<BigInt, _>(stub.file_length)
                                .bind::<Text, _>(&stub.referral_metadata)
                                .bind::<Text, _>(&stub.context_metadata)
                                .bind::<BigInt, _>(now)
                                .bind::<BigInt, _>(now)
                                .execute(c)?;
                        }
                    }
                    edit.created_at = now;
                    diesel::insert_into(message_edits::table)
                        .values(&edit)
                        .on_conflict_do_nothing()
                        .execute(c)?;
                    Ok(EditOutcome::Applied)
                })
            })
            .await
    }

    /// Edit history of a message, oldest first (GOWA `GetMessageEdits`).
    pub async fn message_edits(&self, device: &str, id: &str) -> anyhow::Result<Vec<MessageEdit>> {
        let (device, id) = (device.to_owned(), id.to_owned());
        self.db
            .run(move |c| {
                message_edits::table
                    .filter(message_edits::device_id.eq(device))
                    .filter(message_edits::original_message_id.eq(id))
                    .order((
                        message_edits::edited_at.asc(),
                        message_edits::created_at.asc(),
                    ))
                    .select(MessageEdit::as_select())
                    .load(c)
            })
            .await
    }

    /// Oldest stored message of a chat (GOWA `GetOldestMessageByDevice`).
    pub async fn oldest_message(
        &self,
        device: &str,
        chat: &str,
    ) -> anyhow::Result<Option<Message>> {
        let (device, chat) = (device.to_owned(), chat.to_owned());
        self.db
            .run(move |c| {
                messages::table
                    .filter(messages::chat_jid.eq(chat))
                    .filter(messages::device_id.eq(device))
                    .order((messages::timestamp.asc(), messages::id.asc()))
                    .select(Message::as_select())
                    .first(c)
                    .optional()
            })
            .await
    }
}

/// Attach reactions, oldest first (GOWA `loadMessageReactions`).
fn with_reactions(
    conn: &mut SqliteConnection,
    device: &str,
    chat: &str,
    rows: Vec<Message>,
) -> QueryResult<Vec<MessageWithReactions>> {
    let mut by_id: std::collections::HashMap<String, Vec<Reaction>> = Default::default();
    let ids: Vec<&str> = rows.iter().map(|m| m.id.as_str()).collect();
    for batch in ids.chunks(500) {
        let found: Vec<Reaction> = message_reactions::table
            .filter(message_reactions::device_id.eq(device))
            .filter(message_reactions::chat_jid.eq(chat))
            .filter(message_reactions::message_id.eq_any(batch))
            .order((
                message_reactions::reaction_timestamp.asc(),
                message_reactions::created_at.asc(),
            ))
            .select(Reaction::as_select())
            .load(conn)?;
        for r in found {
            by_id.entry(r.message_id.clone()).or_default().push(r);
        }
    }
    Ok(rows
        .into_iter()
        .map(|message| {
            let reactions = by_id.remove(&message.id).unwrap_or_default();
            MessageWithReactions { message, reactions }
        })
        .collect())
}
