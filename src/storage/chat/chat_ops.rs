//! Chat-level queries and mutations.

use diesel::prelude::*;

use super::{
    Chat, ChatFilter, ChatStore, chats, clamp_limit, like_pattern, message_edits,
    message_reactions, messages, upsert_chat,
};

impl ChatStore {
    // ---- chats ----

    /// Create or update a chat (GOWA `StoreChat`); `created_at` is kept.
    pub async fn store_chat(&self, chat: Chat) -> anyhow::Result<()> {
        let now = crate::device::now();
        self.db.run(move |c| upsert_chat(c, &chat, now)).await?;
        Ok(())
    }

    pub async fn get_chat(&self, device: &str, jid: &str) -> anyhow::Result<Option<Chat>> {
        let (device, jid) = (device.to_owned(), jid.to_owned());
        self.db
            .run(move |c| {
                chats::table
                    .find((jid, device))
                    .select(Chat::as_select())
                    .first(c)
                    .optional()
            })
            .await
    }

    /// `(jid, name)` of every stored group chat of a device.
    pub async fn group_chats(&self, device: &str) -> anyhow::Result<Vec<(String, String)>> {
        let device = device.to_owned();
        self.db
            .run(move |c| {
                chats::table
                    .filter(chats::device_id.eq(&device))
                    .filter(chats::jid.like("%@g.us"))
                    .order(chats::last_message_time.desc())
                    .select((chats::jid, chats::name))
                    .load(c)
            })
            .await
    }

    /// Set the name of an already stored chat (a subject change announced by
    /// the server); unknown chats are left alone.
    pub async fn rename_chat(&self, device: &str, jid: &str, name: &str) -> anyhow::Result<bool> {
        let (device, jid, name) = (device.to_owned(), jid.to_owned(), name.to_owned());
        let now = crate::device::now();
        let changed = self
            .db
            .run(move |c| {
                diesel::update(chats::table.find((&jid, &device)))
                    .set((chats::name.eq(&name), chats::updated_at.eq(now)))
                    .execute(c)
            })
            .await?;
        Ok(changed > 0)
    }

    /// Rename a chat only while it still carries `expected` (so a name set
    /// meanwhile by a message or history sync is never overwritten).
    pub async fn rename_chat_if(
        &self,
        device: &str,
        jid: &str,
        expected: &str,
        name: &str,
    ) -> anyhow::Result<bool> {
        let (device, jid, expected, name) = (
            device.to_owned(),
            jid.to_owned(),
            expected.to_owned(),
            name.to_owned(),
        );
        let now = crate::device::now();
        let changed = self
            .db
            .run(move |c| {
                diesel::update(
                    chats::table
                        .find((&jid, &device))
                        .filter(chats::name.eq(&expected)),
                )
                .set((chats::name.eq(&name), chats::updated_at.eq(now)))
                .execute(c)
            })
            .await?;
        Ok(changed > 0)
    }

    /// First stored chat among `keys` (GOWA `storedChat`).
    pub async fn first_chat(&self, device: &str, keys: &[String]) -> anyhow::Result<Option<Chat>> {
        for key in keys {
            if let Some(chat) = self.get_chat(device, key).await? {
                return Ok(Some(chat));
            }
        }
        Ok(None)
    }

    fn chat_query(filter: &ChatFilter) -> chats::BoxedQuery<'static, diesel::sqlite::Sqlite> {
        let mut q = chats::table
            .filter(chats::device_id.eq(filter.device_id.clone()))
            .into_boxed();
        if !filter.search_name.is_empty() {
            q = q.filter(
                chats::name
                    .like(like_pattern(&filter.search_name))
                    .escape('\\'),
            );
        }
        if filter.has_media {
            q = q.filter(diesel::dsl::exists(
                messages::table
                    .filter(messages::chat_jid.eq(chats::jid))
                    .filter(messages::device_id.eq(chats::device_id))
                    .filter(messages::media_type.ne_all(["", "call"])),
            ));
        }
        if let Some(archived) = filter.archived {
            q = q.filter(chats::archived.eq(archived));
        }
        q
    }

    /// GOWA `GetChats`: newest activity first.
    pub async fn list_chats(&self, filter: ChatFilter) -> anyhow::Result<Vec<Chat>> {
        self.db
            .run(move |c| {
                let mut q = Self::chat_query(&filter)
                    .order(chats::last_message_time.desc())
                    .select(Chat::as_select());
                if filter.limit > 0 {
                    q = q.limit(clamp_limit(filter.limit));
                    if filter.offset > 0 {
                        q = q.offset(filter.offset);
                    }
                }
                q.load(c)
            })
            .await
    }

    /// GOWA `GetFilteredChatCount`.
    pub async fn count_chats(&self, filter: ChatFilter) -> anyhow::Result<i64> {
        self.db
            .run(move |c| Self::chat_query(&filter).count().get_result(c))
            .await
    }

    /// Delete a chat with its messages, reactions and edits.
    pub async fn delete_chat(&self, device: &str, jid: &str) -> anyhow::Result<()> {
        let (device, jid) = (device.to_owned(), jid.to_owned());
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    diesel::delete(
                        message_reactions::table
                            .filter(message_reactions::device_id.eq(&device))
                            .filter(message_reactions::chat_jid.eq(&jid)),
                    )
                    .execute(c)?;
                    diesel::delete(
                        message_edits::table
                            .filter(message_edits::device_id.eq(&device))
                            .filter(message_edits::chat_jid.eq(&jid)),
                    )
                    .execute(c)?;
                    diesel::delete(
                        messages::table
                            .filter(messages::device_id.eq(&device))
                            .filter(messages::chat_jid.eq(&jid)),
                    )
                    .execute(c)?;
                    diesel::delete(chats::table.find((&jid, &device))).execute(c)
                })
            })
            .await?;
        Ok(())
    }
}
