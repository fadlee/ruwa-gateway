//! Poll definitions (GOWA `sqlite_repository_poll.go`): the option
//! catalogue that maps vote hashes back to names, plus the creator and
//! message secret that open votes and poll updates (whatsmeow keeps the
//! secret in its own store; whatsapp-rust does not expose one).

use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use super::ChatStore;

diesel::table! {
    poll_definitions (device_id, chat_jid, poll_message_id) {
        device_id -> Text,
        chat_jid -> Text,
        poll_message_id -> Text,
        question -> Text,
        options_json -> Text,
        selectable_option_count -> Integer,
        version -> Text,
        creator_jid -> Text,
        secret -> Binary,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

/// One poll option: its name and the lowercase hex SHA-256 of the name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollOption {
    pub name: String,
    pub hash: String,
}

impl PollOption {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            hash: hex::encode(crate::wa::sdk::wacore::poll::compute_option_hash(name)),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollDefinition {
    pub device_id: String,
    pub chat_jid: String,
    pub poll_message_id: String,
    pub question: String,
    pub options: Vec<PollOption>,
    pub selectable_option_count: u32,
    /// `v1`..`v6`: the creation message field WhatsApp used.
    pub version: String,
    /// The poll's author; empty when unknown.
    pub creator_jid: String,
    /// `messageContextInfo.messageSecret`; empty when unknown.
    pub secret: Vec<u8>,
    pub created_at: i64,
    /// Milliseconds of the creation or edit this definition comes from.
    pub updated_at: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = poll_definitions)]
struct Row {
    device_id: String,
    chat_jid: String,
    poll_message_id: String,
    question: String,
    options_json: String,
    selectable_option_count: i32,
    version: String,
    creator_jid: String,
    secret: Vec<u8>,
    created_at: i64,
    updated_at: i64,
}

impl Row {
    fn from_definition(d: &PollDefinition) -> anyhow::Result<Self> {
        Ok(Self {
            device_id: d.device_id.clone(),
            chat_jid: d.chat_jid.clone(),
            poll_message_id: d.poll_message_id.clone(),
            question: d.question.clone(),
            options_json: serde_json::to_string(&d.options)?,
            selectable_option_count: d.selectable_option_count.min(i32::MAX as u32) as i32,
            version: d.version.clone(),
            creator_jid: d.creator_jid.clone(),
            secret: d.secret.clone(),
            created_at: d.created_at,
            updated_at: d.updated_at,
        })
    }

    fn into_definition(self) -> PollDefinition {
        PollDefinition {
            options: serde_json::from_str(&self.options_json).unwrap_or_default(),
            device_id: self.device_id,
            chat_jid: self.chat_jid,
            poll_message_id: self.poll_message_id,
            question: self.question,
            selectable_option_count: self.selectable_option_count.max(0) as u32,
            version: self.version,
            creator_jid: self.creator_jid,
            secret: self.secret,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

impl ChatStore {
    /// GOWA `UpsertPollDefinition`: the catalogue of a newer creation or
    /// edit replaces an older one; a known creator or secret is never
    /// replaced by an empty one.
    pub async fn upsert_poll(&self, definition: PollDefinition) -> anyhow::Result<()> {
        anyhow::ensure!(
            !definition.device_id.trim().is_empty()
                && !definition.chat_jid.trim().is_empty()
                && !definition.poll_message_id.trim().is_empty(),
            "poll definition requires device_id, chat_jid, and poll_message_id"
        );
        let mut row = Row::from_definition(&definition)?;
        if row.created_at == 0 {
            row.created_at = crate::device::now();
        }
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    let key = (&row.device_id, &row.chat_jid, &row.poll_message_id);
                    let existing: Option<Row> = poll_definitions::table
                        .find(key)
                        .select(Row::as_select())
                        .first(c)
                        .optional()?;
                    let Some(existing) = existing else {
                        return diesel::insert_into(poll_definitions::table)
                            .values(&row)
                            .execute(c)
                            .map(|_| ());
                    };
                    let creator = if row.creator_jid.is_empty() {
                        existing.creator_jid.clone()
                    } else {
                        row.creator_jid.clone()
                    };
                    let secret = if row.secret.is_empty() {
                        existing.secret.clone()
                    } else {
                        row.secret.clone()
                    };
                    let target = poll_definitions::table.find(key);
                    if row.updated_at > existing.updated_at {
                        diesel::update(target)
                            .set((
                                poll_definitions::question.eq(&row.question),
                                poll_definitions::options_json.eq(&row.options_json),
                                poll_definitions::selectable_option_count
                                    .eq(row.selectable_option_count),
                                poll_definitions::version.eq(&row.version),
                                poll_definitions::creator_jid.eq(creator),
                                poll_definitions::secret.eq(secret),
                                poll_definitions::updated_at.eq(row.updated_at),
                            ))
                            .execute(c)?;
                    } else {
                        diesel::update(target)
                            .set((
                                poll_definitions::creator_jid.eq(creator),
                                poll_definitions::secret.eq(secret),
                            ))
                            .execute(c)?;
                    }
                    Ok(())
                })
            })
            .await
    }

    /// GOWA `GetPollDefinition`.
    pub async fn poll(
        &self,
        device: &str,
        chat: &str,
        poll_id: &str,
    ) -> anyhow::Result<Option<PollDefinition>> {
        let key = (device.to_owned(), chat.to_owned(), poll_id.to_owned());
        let row = self
            .db
            .run(move |c| {
                poll_definitions::table
                    .find(key)
                    .select(Row::as_select())
                    .first(c)
                    .optional()
            })
            .await?;
        Ok(row.map(Row::into_definition))
    }

    /// GOWA `GetPollDefinitionByIDAndDevice`: the only poll with this id on
    /// the account; an id stored under two chats is ambiguous.
    pub async fn poll_by_id(
        &self,
        device: &str,
        poll_id: &str,
    ) -> anyhow::Result<Option<PollDefinition>> {
        let (device, id) = (device.to_owned(), poll_id.to_owned());
        let rows: Vec<Row> = self
            .db
            .run(move |c| {
                poll_definitions::table
                    .filter(poll_definitions::device_id.eq(device))
                    .filter(poll_definitions::poll_message_id.eq(id))
                    .order(poll_definitions::chat_jid.asc())
                    .limit(2)
                    .select(Row::as_select())
                    .load(c)
            })
            .await?;
        anyhow::ensure!(rows.len() < 2, "poll definition {poll_id} is ambiguous");
        Ok(rows.into_iter().next().map(Row::into_definition))
    }

    /// GOWA `AppendPollOption`: a repeated hash is the same delivery again.
    pub async fn append_poll_option(
        &self,
        device: &str,
        chat: &str,
        poll_id: &str,
        option: PollOption,
    ) -> anyhow::Result<()> {
        let key = (device.to_owned(), chat.to_owned(), poll_id.to_owned());
        let now = chrono::Utc::now().timestamp_millis();
        self.db
            .run(move |c| {
                c.transaction(|c| {
                    let target = poll_definitions::table.find((&key.0, &key.1, &key.2));
                    let Some(raw): Option<String> = target
                        .select(poll_definitions::options_json)
                        .first(c)
                        .optional()?
                    else {
                        return Ok(false);
                    };
                    let mut options: Vec<PollOption> =
                        serde_json::from_str(&raw).unwrap_or_default();
                    if options.iter().any(|o| o.hash == option.hash) {
                        return Ok(true);
                    }
                    options.push(option);
                    let encoded = serde_json::to_string(&options).unwrap_or_else(|_| raw.clone());
                    let updated: i64 = target.select(poll_definitions::updated_at).first(c)?;
                    diesel::update(target)
                        .set((
                            poll_definitions::options_json.eq(encoded),
                            poll_definitions::updated_at.eq(updated.max(now)),
                        ))
                        .execute(c)?;
                    Ok(true)
                })
            })
            .await
            .and_then(|found: bool| {
                anyhow::ensure!(found, "poll definition not found");
                Ok(())
            })
    }
}
