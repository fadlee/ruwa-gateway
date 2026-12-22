//! Reads for send pacing (GOWA `sqlite_repository_send_pacing.go`). Call log
//! rows are neither sends nor conversation history.

use std::collections::HashMap;

use diesel::{
    prelude::*,
    sql_query,
    sql_types::{BigInt, Bool, Text},
};

use super::ChatStore;

/// A conversation this account may have started, under both of its keys.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChatStart {
    pub chat: String,
    /// The LID of a phone chat; empty when unknown.
    pub alias: String,
    /// Unix seconds of our first message.
    pub at: i64,
}

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type = Text)]
    id: String,
}

#[derive(QueryableByName)]
struct Start {
    #[diesel(sql_type = Text)]
    chat_jid: String,
    #[diesel(sql_type = BigInt)]
    at: i64,
}

#[derive(QueryableByName)]
struct Found {
    #[diesel(sql_type = Bool)]
    found: bool,
}

#[derive(QueryableByName)]
struct Total {
    #[diesel(sql_type = BigInt)]
    total: i64,
}

pub(super) const SENT_SINCE: &str = "SELECT m.id FROM messages m
    WHERE m.device_id = ? AND m.is_from_me AND m.timestamp >= ? AND m.media_type <> 'call'";

impl ChatStore {
    /// Changes whenever a message event or history batch may have added
    /// outgoing rows. API sends do not count: pacing has seen them already.
    pub fn outgoing_revision(&self, device: &str) -> u64 {
        let mut revisions = self.outgoing.lock().expect("outgoing revisions");
        if let Some(revision) = revisions.get(device) {
            return *revision;
        }
        revisions.insert(device.to_owned(), 0);
        0
    }

    /// Only accounts pacing has asked about are tracked.
    pub(super) fn note_outgoing(&self, device: &str) {
        if let Some(revision) = self
            .outgoing
            .lock()
            .expect("outgoing revisions")
            .get_mut(device)
        {
            *revision += 1;
        }
    }

    /// Ids of the account's own messages since `since`.
    pub async fn sent_ids_since(&self, device: &str, since: i64) -> anyhow::Result<Vec<String>> {
        let device = device.to_owned();
        self.db
            .run(move |c| {
                sql_query(SENT_SINCE)
                    .bind::<Text, _>(device)
                    .bind::<BigInt, _>(since)
                    .load::<Id>(c)
            })
            .await
            .map(|rows| rows.into_iter().map(|r| r.id).collect())
    }

    pub async fn has_chat_history(
        &self,
        device: &str,
        chat: &str,
        alias: &str,
    ) -> anyhow::Result<bool> {
        let (device, chat, alias) = (device.to_owned(), chat.to_owned(), alias.to_owned());
        self.db
            .run(move |c| {
                sql_query(
                    "SELECT EXISTS (SELECT 1 FROM messages WHERE device_id = ?
                        AND chat_jid IN (?, NULLIF(?, '')) AND media_type <> 'call') AS found",
                )
                .bind::<Text, _>(device)
                .bind::<Text, _>(chat)
                .bind::<Text, _>(alias)
                .get_result::<Found>(c)
            })
            .await
            .map(|row| row.found)
    }

    /// Direct chats whose first message is ours and not older than `since`.
    /// An incoming message wins a tie with a reply in the same second.
    pub async fn chat_starts_since(
        &self,
        device: &str,
        since: i64,
    ) -> anyhow::Result<HashMap<String, i64>> {
        let device = device.to_owned();
        self.db
            .run(move |c| {
                sql_query(
                    "SELECT DISTINCT m.chat_jid, m.timestamp AS at FROM messages m
                    WHERE m.device_id = ? AND m.is_from_me AND m.timestamp >= ?
                        AND m.media_type <> 'call'
                        AND (m.chat_jid LIKE '%@s.whatsapp.net' OR m.chat_jid LIKE '%@lid')
                        AND NOT EXISTS (SELECT 1 FROM messages p
                            WHERE p.chat_jid = m.chat_jid AND p.device_id = m.device_id
                                AND p.timestamp <= m.timestamp AND p.media_type <> 'call'
                                AND (p.timestamp < m.timestamp OR NOT p.is_from_me))",
                )
                .bind::<Text, _>(device)
                .bind::<BigInt, _>(since)
                .load::<Start>(c)
            })
            .await
            .map(|rows| rows.into_iter().map(|r| (r.chat_jid, r.at)).collect())
    }

    /// How many candidates are still conversations we started: history that
    /// arrived later, under either key, turns a start into a reply.
    pub async fn count_chat_starts(
        &self,
        device: &str,
        candidates: &[ChatStart],
    ) -> anyhow::Result<usize> {
        if candidates.is_empty() {
            return Ok(0);
        }
        let device = device.to_owned();
        let candidates = serde_json::to_string(candidates)?;
        self.db
            .run(move |c| {
                sql_query(
                    "SELECT COUNT(*) AS total FROM json_each(?) AS c
                    WHERE NOT EXISTS (SELECT 1 FROM messages m
                        WHERE m.device_id = ?
                            AND m.chat_jid IN (json_extract(c.value, '$.chat'),
                                NULLIF(json_extract(c.value, '$.alias'), ''))
                            AND m.media_type <> 'call'
                            AND m.timestamp <= json_extract(c.value, '$.at')
                            AND (m.timestamp < json_extract(c.value, '$.at') OR NOT m.is_from_me))",
                )
                .bind::<Text, _>(candidates)
                .bind::<Text, _>(device)
                .get_result::<Total>(c)
            })
            .await
            .map(|row| row.total as usize)
    }
}
