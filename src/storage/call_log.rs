//! Persistent call log storage (`GET /call/logs`).

use diesel::prelude::*;

use super::Db;

diesel::table! {
    call_logs (id) {
        id -> Text,
        device_id -> Text,
        call_id -> Text,
        chat_jid -> Text,
        sender_jid -> Text,
        timestamp -> BigInt,
        is_from_me -> Bool,
        auto_rejected -> Bool,
        remote_platform -> Text,
        remote_version -> Text,
        group_jid -> Text,
    }
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = call_logs)]
pub struct CallLogRecord {
    pub id: String,
    pub device_id: String,
    pub call_id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub timestamp: i64,
    pub is_from_me: bool,
    pub auto_rejected: bool,
    pub remote_platform: String,
    pub remote_version: String,
    pub group_jid: String,
}

#[derive(Clone)]
pub struct CallLogStore {
    db: Db,
}

impl CallLogStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub async fn insert(&self, record: CallLogRecord) -> anyhow::Result<()> {
        self.db
            .run(move |c| {
                diesel::replace_into(call_logs::table)
                    .values(&record)
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn list(
        &self,
        device_id: &str,
        chat_jid: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<(Vec<CallLogRecord>, i64)> {
        let dev = device_id.to_owned();
        let chat = chat_jid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.db
            .run(move |c| {
                let mut count_q = call_logs::table
                    .filter(call_logs::device_id.eq(&dev))
                    .into_boxed();
                if let Some(ref jid) = chat {
                    count_q = count_q.filter(call_logs::chat_jid.eq(jid));
                }
                let total: i64 = count_q.count().get_result(c)?;

                let mut rows_q = call_logs::table
                    .filter(call_logs::device_id.eq(&dev))
                    .into_boxed();
                if let Some(ref jid) = chat {
                    rows_q = rows_q.filter(call_logs::chat_jid.eq(jid));
                }
                let rows = rows_q
                    .order((call_logs::timestamp.desc(), call_logs::id.desc()))
                    .limit(limit)
                    .offset(offset)
                    .select(CallLogRecord::as_select())
                    .load(c)?;
                Ok((rows, total))
            })
            .await
    }
}
