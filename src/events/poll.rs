//! The structured `poll` object of `message` webhooks (GOWA
//! `infrastructure/whatsapp/poll_event.go`): creations, votes, edits and
//! added options.

use serde::Serialize;
use serde_json::Value;

use super::{IncomingMessage, Resolver};
use crate::{
    storage::chat::{PollDefinition, PollOption},
    wa::{Jid, jid::parse_jid, message as msgx, proto},
};

pub const RESOLVED: &str = "resolved";
pub const PARTIALLY_RESOLVED: &str = "partially_resolved";
pub const DEFINITION_MISSING: &str = "definition_missing";
pub const DECRYPT_FAILED: &str = "decrypt_failed";

/// GOWA `webhookPollPayload`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PollPayload {
    #[serde(rename = "type")]
    pub kind: String,
    pub poll_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub question: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PollOption>,
    #[serde(rename = "selectable_options_count", skip_serializing_if = "is_zero")]
    pub selectable_option_count: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_options: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_option_hashes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolution_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_option: Option<PollOption>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl PollPayload {
    /// GOWA `webhookPollFromDefinition`.
    fn from_definition(kind: &str, definition: Option<&PollDefinition>) -> Self {
        let mut payload = Self {
            kind: kind.to_owned(),
            ..Default::default()
        };
        if let Some(d) = definition {
            payload.poll_id = d.poll_message_id.clone();
            payload.question = d.question.clone();
            payload.options = d.options.clone();
            payload.selectable_option_count = d.selectable_option_count;
            payload.version = d.version.clone();
        }
        payload
    }

    /// GOWA `pollWebhookBody`: the `body` when the message has none.
    pub fn body(&self) -> String {
        let with = |prefix: &str, value: &str| {
            if value.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}: {value}")
            }
        };
        match self.kind.as_str() {
            "creation" => with("Poll", &self.question),
            "edit" => with("Poll edited", &self.question),
            "add_option" => with(
                "Poll option added",
                self.added_option.as_ref().map_or("", |o| o.name.as_str()),
            ),
            "vote" => {
                let selected = self.selected_options.as_deref();
                match (self.resolution_status.as_str(), selected) {
                    (RESOLVED, Some([])) => "Poll vote cleared".to_owned(),
                    (RESOLVED, Some(names)) => format!("Poll vote: {}", names.join(", ")),
                    (PARTIALLY_RESOLVED, Some(names)) if !names.is_empty() => {
                        format!("Poll vote: {} (partially resolved)", names.join(", "))
                    }
                    _ => {
                        let label = self.resolution_status.replace('_', " ");
                        if self.poll_id.is_empty() {
                            format!("Poll vote ({label})")
                        } else {
                            format!("Poll vote: {} ({label})", self.poll_id)
                        }
                    }
                }
            }
            _ => "Poll".to_owned(),
        }
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// GOWA `pollDefinitionFromCreation`. `key` is the storage partition; an
/// empty one is filled in by whoever stores the definition.
#[allow(clippy::too_many_arguments)]
pub fn definition(
    key: &str,
    chat: &str,
    id: &str,
    version: &str,
    poll: &proto::message::PollCreationMessage,
    timestamp: i64,
    creator: &str,
    secret: Option<Vec<u8>>,
) -> PollDefinition {
    PollDefinition {
        device_id: key.to_owned(),
        chat_jid: chat.to_owned(),
        poll_message_id: id.to_owned(),
        question: poll.name.clone().unwrap_or_default(),
        options: poll
            .options
            .iter()
            .map(|o| PollOption::new(o.option_name.as_deref().unwrap_or_default()))
            .collect(),
        selectable_option_count: poll.selectable_options_count.unwrap_or_default(),
        version: version.to_owned(),
        creator_jid: creator.to_owned(),
        secret: secret.unwrap_or_default(),
        created_at: timestamp,
        updated_at: timestamp.saturating_mul(1000),
    }
}

/// GOWA `resolvePollSelections`.
pub fn resolve_selections(
    definition: Option<&PollDefinition>,
    selected: &[Vec<u8>],
) -> (Vec<String>, Vec<String>, &'static str) {
    let mut names = Vec::with_capacity(selected.len());
    let mut hashes = Vec::with_capacity(selected.len());
    let mut unmatched = 0;
    for raw in selected {
        let hash = hex::encode(raw);
        match definition.and_then(|d| {
            d.options
                .iter()
                .find(|o| o.hash.eq_ignore_ascii_case(&hash))
        }) {
            Some(option) => names.push(option.name.clone()),
            None => unmatched += 1,
        }
        hashes.push(hash);
    }
    let status = match (definition, unmatched) {
        (None, _) => DEFINITION_MISSING,
        (Some(_), 0) => RESOLVED,
        _ => PARTIALLY_RESOLVED,
    };
    (names, hashes, status)
}

/// GOWA `pollChatIDs`: the chat as stored (phone form) and as received,
/// then the same for a chat the poll key references.
async fn chat_ids<R: Resolver>(r: &R, chat: &Jid, referenced: Option<&str>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut add = |id: String| {
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    };
    let mut jids = vec![chat.clone()];
    if let Some(j) = referenced
        .filter(|s| !s.is_empty())
        .and_then(|s| parse_jid(s).ok())
    {
        jids.push(j);
    }
    for jid in jids {
        add(super::normalize(r, &jid).await.to_non_ad().to_string());
        add(jid.to_non_ad().to_string());
    }
    ids
}

/// GOWA `preparePollWebhookPayload`: the `poll` object of a message, or
/// `None` when it is not a poll interaction.
pub async fn prepare<R: Resolver>(r: &R, m: &IncomingMessage) -> Option<PollPayload> {
    let msg = msgx::unwrap(&m.message);
    let ids = chat_ids(r, &m.chat, None).await;
    let chat = ids.first().cloned().unwrap_or_default();

    if let Some((poll, version)) = msgx::poll_creation(msg) {
        let definition = definition("", &chat, &m.id, version, poll, m.timestamp, "", None);
        return Some(PollPayload::from_definition("creation", Some(&definition)));
    }

    if let Some(update) = msg.poll_update_message.as_option() {
        let key = update.poll_creation_message_key.as_option();
        let poll_id = key.and_then(|k| k.id.clone()).unwrap_or_default();
        let ids = chat_ids(r, &m.chat, key.and_then(|k| k.remote_jid.as_deref())).await;
        let definition = r.poll_definition(&ids, &poll_id).await;
        let mut payload = PollPayload::from_definition("vote", definition.as_ref());
        payload.poll_id = poll_id;
        let vote = update.vote.as_option();
        let hashes = match (definition.as_ref(), vote) {
            (Some(d), Some(v)) => match (v.enc_payload.as_deref(), v.enc_iv.as_deref()) {
                (Some(payload), Some(iv)) => r.decrypt_poll_vote(d, m, payload, iv).await,
                _ => None,
            },
            _ => None,
        };
        let Some(hashes) = hashes else {
            payload.resolution_status = DECRYPT_FAILED.to_owned();
            return Some(payload);
        };
        let (names, hashes, status) = resolve_selections(definition.as_ref(), &hashes);
        payload.selected_options = Some(names);
        payload.selected_option_hashes = Some(hashes);
        payload.resolution_status = status.to_owned();
        return Some(payload);
    }

    if let Some(add) = msg.poll_add_option_message.as_option() {
        let key = add.poll_creation_message_key.as_option();
        let poll_id = key.and_then(|k| k.id.clone()).unwrap_or_default();
        let ids = chat_ids(r, &m.chat, key.and_then(|k| k.remote_jid.as_deref())).await;
        return Some(add_option(r, &ids, &poll_id, add).await);
    }

    let secret = msg.secret_encrypted_message.as_option()?;
    use proto::message::secret_encrypted_message::SecretEncType as T;
    let kind = match secret.secret_enc_type? {
        T::PollEdit => "edit",
        T::PollAddOption => "add_option",
        _ => return None,
    };
    let key = secret.target_message_key.as_option();
    let poll_id = key.and_then(|k| k.id.clone()).unwrap_or_default();
    let ids = chat_ids(r, &m.chat, key.and_then(|k| k.remote_jid.as_deref())).await;
    let definition = r.poll_definition(&ids, &poll_id).await;
    let degraded = |definition: Option<&PollDefinition>| {
        let mut payload = PollPayload::from_definition(kind, definition);
        payload.poll_id = poll_id.clone();
        payload.resolution_status = DECRYPT_FAILED.to_owned();
        payload
    };
    let decrypted = match &definition {
        Some(d) => r.decrypt_poll_update(d, m, secret).await,
        None => None,
    };
    let Some(decrypted) = decrypted else {
        return Some(degraded(definition.as_ref()));
    };
    let decrypted = msgx::unwrap(&decrypted);
    if kind == "add_option" {
        return Some(match decrypted.poll_add_option_message.as_option() {
            Some(add) => add_option(r, &ids, &poll_id, add).await,
            None => degraded(definition.as_ref()),
        });
    }
    let Some((poll, version)) = msgx::poll_creation(decrypted) else {
        return Some(degraded(definition.as_ref()));
    };
    let stored = definition.as_ref().map_or(chat, |d| d.chat_jid.clone());
    let edited = self::definition("", &stored, &poll_id, version, poll, m.timestamp, "", None);
    r.save_poll_definition(edited.clone()).await;
    Some(PollPayload::from_definition("edit", Some(&edited)))
}

/// GOWA `preparePollAddOptionPayload`.
async fn add_option<R: Resolver>(
    r: &R,
    ids: &[String],
    poll_id: &str,
    add: &proto::message::PollAddOptionMessage,
) -> PollPayload {
    let name = add
        .add_option
        .as_option()
        .and_then(|o| o.option_name.clone())
        .unwrap_or_default();
    let option = PollOption::new(&name);
    let chat = match r.poll_definition(ids, poll_id).await {
        Some(d) => d.chat_jid,
        None => ids.first().cloned().unwrap_or_default(),
    };
    if !name.is_empty() {
        r.append_poll_option(&chat, poll_id, option.clone()).await;
    }
    let definition = r
        .poll_definition(std::slice::from_ref(&chat), poll_id)
        .await;
    let mut payload = PollPayload::from_definition("add_option", definition.as_ref());
    payload.poll_id = poll_id.to_owned();
    payload.added_option = Some(option);
    if payload.question.is_empty() {
        payload.resolution_status = DEFINITION_MISSING.to_owned();
    }
    payload
}
