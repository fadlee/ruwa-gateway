//! Chat storage (GOWA `infrastructure/chatstorage/sqlite_repository.go`):
//! chats, messages, reactions, and edit history.
//!
//! Rows are partitioned by `device_id`, which is the account JID (non-AD)
//! once paired, else the slot id — the key GOWA uses. Times are unix seconds.
//! Every query is device-scoped; GOWA's global lookups are not ported.

mod chat_ops;
mod contact_ops;
mod message_ops;
mod models;
mod pacing_ops;
mod poll_ops;

pub use models::{
    Chat, ChatFilter, Contact, ContactName, EditOutcome, MAX_LIMIT, Message, MessageEdit,
    MessageFilter, MessageWithReactions, Reaction,
};
pub use pacing_ops::ChatStart;
pub use poll_ops::{PollDefinition, PollOption};

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use diesel::{
    prelude::*,
    sql_types::{BigInt, Binary, Bool, Integer, Nullable, Text},
};

use super::Db;
use models::{chats, contacts, message_edits, message_reactions, messages};

#[derive(Clone)]
pub struct ChatStore {
    pub(super) db: Db,
    /// Revision per account for send pacing (GOWA `outgoingRevisions`).
    outgoing: Arc<Mutex<HashMap<String, u64>>>,
}

pub(super) const UPSERT_MESSAGE: &str = "
    INSERT INTO messages (
        id, chat_jid, device_id, sender, content, timestamp, is_from_me,
        media_type, call_metadata, filename, url, direct_path, media_key, file_sha256,
        file_enc_sha256, file_length, referral_metadata, context_metadata, created_at, updated_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT (id, chat_jid, device_id) DO UPDATE SET
        sender = excluded.sender,
        content = CONTENT_RULE,
        timestamp = excluded.timestamp,
        is_from_me = excluded.is_from_me,
        media_type = excluded.media_type,
        call_metadata = excluded.call_metadata,
        filename = excluded.filename,
        url = excluded.url,
        direct_path = excluded.direct_path,
        media_key = excluded.media_key,
        file_sha256 = excluded.file_sha256,
        file_enc_sha256 = excluded.file_enc_sha256,
        file_length = excluded.file_length,
        referral_metadata = excluded.referral_metadata,
        context_metadata = COALESCE(NULLIF(excluded.context_metadata, ''), messages.context_metadata, ''),
        updated_at = excluded.updated_at
";

/// Replays overwrite content (GOWA `StoreMessage`).
pub(super) const CONTENT_REPLACE: &str = "excluded.content";
/// A sent message never rolls back an edit stored before it (GOWA
/// `storeSentMessagePreservingEdits`).
pub(super) const CONTENT_KEEP_EDITED: &str = "CASE WHEN EXISTS (
            SELECT 1 FROM message_edits e
            WHERE e.original_message_id = messages.id
              AND e.chat_jid = messages.chat_jid
              AND e.device_id = messages.device_id
        ) THEN messages.content ELSE excluded.content END";

pub(super) fn upsert_message(
    conn: &mut SqliteConnection,
    m: &Message,
    content_rule: &str,
    now: i64,
) -> QueryResult<usize> {
    if m.is_empty() {
        return Ok(0);
    }
    diesel::sql_query(UPSERT_MESSAGE.replace("CONTENT_RULE", content_rule))
        .bind::<Text, _>(&m.id)
        .bind::<Text, _>(&m.chat_jid)
        .bind::<Text, _>(&m.device_id)
        .bind::<Text, _>(&m.sender)
        .bind::<Text, _>(&m.content)
        .bind::<BigInt, _>(m.timestamp)
        .bind::<Bool, _>(m.is_from_me)
        .bind::<Text, _>(&m.media_type)
        .bind::<Text, _>(&m.call_metadata)
        .bind::<Text, _>(&m.filename)
        .bind::<Text, _>(&m.url)
        .bind::<Text, _>(&m.direct_path)
        .bind::<Nullable<Binary>, _>(&m.media_key)
        .bind::<Nullable<Binary>, _>(&m.file_sha256)
        .bind::<Nullable<Binary>, _>(&m.file_enc_sha256)
        .bind::<BigInt, _>(m.file_length)
        .bind::<Text, _>(&m.referral_metadata)
        .bind::<Text, _>(&m.context_metadata)
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(now)
        .execute(conn)
}

pub(super) fn upsert_chat(
    conn: &mut SqliteConnection,
    chat: &Chat,
    now: i64,
) -> QueryResult<usize> {
    diesel::sql_query(
        "INSERT INTO chats (jid, device_id, name, last_message_time, ephemeral_expiration, archived, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (jid, device_id) DO UPDATE SET
            name = excluded.name,
            last_message_time = excluded.last_message_time,
            ephemeral_expiration = excluded.ephemeral_expiration,
            archived = excluded.archived,
            updated_at = excluded.updated_at",
    )
    .bind::<Text, _>(&chat.jid)
    .bind::<Text, _>(&chat.device_id)
    .bind::<Text, _>(&chat.name)
    .bind::<BigInt, _>(chat.last_message_time)
    .bind::<Integer, _>(chat.ephemeral_expiration)
    .bind::<Bool, _>(chat.archived)
    .bind::<BigInt, _>(now)
    .bind::<BigInt, _>(now)
    .execute(conn)
}

pub(super) fn find_message(
    conn: &mut SqliteConnection,
    device: &str,
    chat: &str,
    id: &str,
) -> QueryResult<Option<Message>> {
    messages::table
        .filter(messages::device_id.eq(device))
        .filter(messages::chat_jid.eq(chat))
        .filter(messages::id.eq(id))
        .select(Message::as_select())
        .first(conn)
        .optional()
}

pub(super) fn delete_message_rows(
    conn: &mut SqliteConnection,
    device: &str,
    chat: &str,
    id: &str,
) -> QueryResult<usize> {
    diesel::delete(
        message_reactions::table
            .filter(message_reactions::device_id.eq(device))
            .filter(message_reactions::chat_jid.eq(chat))
            .filter(message_reactions::message_id.eq(id)),
    )
    .execute(conn)?;
    diesel::delete(
        message_edits::table
            .filter(message_edits::device_id.eq(device))
            .filter(message_edits::chat_jid.eq(chat))
            .filter(message_edits::original_message_id.eq(id)),
    )
    .execute(conn)?;
    diesel::delete(
        messages::table
            .filter(messages::device_id.eq(device))
            .filter(messages::chat_jid.eq(chat))
            .filter(messages::id.eq(id)),
    )
    .execute(conn)
}

/// SQL `LIKE` pattern matching `needle` literally (escape char `\`).
pub(super) fn like_pattern(needle: &str) -> String {
    let mut out = String::with_capacity(needle.len() + 2);
    out.push('%');
    for c in needle.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

pub(super) fn clamp_limit(limit: i64) -> i64 {
    limit.min(MAX_LIMIT)
}

impl ChatStore {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            outgoing: Arc::default(),
        }
    }

    // ---- maintenance ----

    /// Drop everything stored under a partition key (GOWA `DeleteDeviceData`).
    pub async fn delete_device_data(&self, device: &str) -> anyhow::Result<()> {
        anyhow::ensure!(!device.is_empty(), "device id is required");
        let device = device.to_owned();
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    diesel::delete(
                        message_reactions::table.filter(message_reactions::device_id.eq(&device)),
                    )
                    .execute(c)?;
                    diesel::delete(
                        message_edits::table.filter(message_edits::device_id.eq(&device)),
                    )
                    .execute(c)?;
                    diesel::delete(messages::table.filter(messages::device_id.eq(&device)))
                        .execute(c)?;
                    diesel::delete(contacts::table.filter(contacts::device_id.eq(&device)))
                        .execute(c)?;
                    diesel::delete(chats::table.filter(chats::device_id.eq(&device))).execute(c)
                })
            })
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
