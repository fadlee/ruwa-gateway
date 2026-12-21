//! Chat mute and deletion across linked devices (GOWA v10.5.0 `DeleteChat`,
//! v10.7.0 `MuteChat`).

use std::{collections::BTreeMap, sync::LazyLock};

use regex::Regex;
use serde::Serialize;

use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    storage::chat::Message,
    usecase::{
        chat::ozzo,
        send::{must_login, resolve_recipient},
    },
    wa::{Jid, Server, jid, proto, sdk::protobuf::MessageField},
};

/// GOWA `MuteChatRequest` after the handler's JSON checks.
#[derive(Debug, Default, Clone)]
pub struct MuteRequest {
    pub muted: Option<bool>,
    pub duration_seconds: i64,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct MuteResponse {
    pub status: String,
    pub message: String,
    pub chat_jid: String,
    pub muted: bool,
    pub duration_seconds: i64,
    /// RFC 3339 end of a timed mute; omitted for an indefinite mute or unmute.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub muted_until: String,
}

/// GOWA `ValidateMuteChat`.
fn validate_mute(chat_jid: &str, req: &MuteRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    if chat_jid.trim().is_empty() {
        errors.insert("chat_jid", "cannot be blank".to_owned());
    }
    if req.muted.is_none() {
        errors.insert("muted", "is required".to_owned());
    }
    ozzo(errors)?;
    match req.duration_seconds {
        0 | 28_800 | 604_800 => Ok(()),
        _ => Err(ApiError::validation(
            "duration_seconds must be one of: 28800 (8h), 604800 (1 week), 0 (always)",
        )),
    }
}

/// `POST /chat/{chat_jid}/mute` (GOWA `MuteChat`): a timed mute ends
/// `duration_seconds` from now; 0 mutes until unmuted.
pub async fn mute(
    device: &DeviceInstance,
    chat_jid: &str,
    req: MuteRequest,
) -> ApiResult<MuteResponse> {
    validate_mute(chat_jid, &req)?;
    let client = must_login(device)?;
    // The mute is keyed by the conversation, never by one of its devices.
    let target = resolve_recipient(&client, chat_jid).await?.to_non_ad();
    let muted = req.muted.unwrap_or_default();
    let actions = client.chat_actions();
    let until = (muted && req.duration_seconds > 0)
        .then(|| chrono::Utc::now() + chrono::Duration::seconds(req.duration_seconds));
    match (muted, until) {
        (false, _) => actions.unmute_chat(&target).await,
        (true, None) => actions.mute_chat(&target).await,
        (true, Some(until)) => {
            actions
                .mute_chat_until(&target, until.timestamp_millis())
                .await
        }
    }
    .map_err(ApiError::internal)?;
    Ok(MuteResponse {
        status: "success".into(),
        message: if muted {
            "Chat muted successfully"
        } else {
            "Chat unmuted successfully"
        }
        .into(),
        chat_jid: chat_jid.to_owned(),
        muted,
        duration_seconds: until.map_or(0, |_| req.duration_seconds),
        muted_until: until.map_or_else(String::new, |u| {
            u.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        }),
    })
}

/// GOWA `deletableChat`: a phone number, LID or group chat.
static DELETABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([1-9][0-9]{0,14}@s\.whatsapp\.net|[0-9]+@lid|[0-9]+(-[0-9]+)?@g\.us)$")
        .expect("valid regex")
});

/// GOWA `ValidateDeleteChat`.
fn validate_delete(chat_jid: &str) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    if chat_jid.is_empty() {
        errors.insert("chat_jid", "cannot be blank".to_owned());
    } else if !DELETABLE.is_match(chat_jid) {
        errors.insert("chat_jid", "must be in a valid format".to_owned());
    }
    ozzo(errors)
}

/// `POST /chat/{chat_jid}/delete` (GOWA `DeleteChat`): delete the chat on
/// every linked device, anchored at the newest stored message, then drop the
/// local history it covered. Other participants keep their copies.
pub async fn delete(device: &DeviceInstance, chat_jid: &str) -> ApiResult<()> {
    let chat_jid = jid::sanitize_phone(chat_jid);
    validate_delete(&chat_jid)?;
    let client = must_login(device)?;
    let target: Jid = chat_jid.parse().map_err(ApiError::internal)?;

    let mut keys = vec![target.to_string()];
    let other = client
        .get_lid_pn_entry(&target)
        .await
        .map_err(|e| ApiError::internal(format!("look up counterpart for {target}: {e}")))?
        .map(|entry| match target.server {
            Server::Lid => Jid::pn(&*entry.phone_number),
            _ => Jid::lid(&*entry.lid),
        });
    if let Some(other) = other {
        keys.push(other.to_non_ad().to_string());
    }

    let partition = device.storage_partition();
    let stored_before = crate::device::now();
    let newest = device
        .chats()
        .newest_message(&partition, keys.clone())
        .await
        .map_err(ApiError::internal)?;
    let through = newest.as_ref().map_or(stored_before, |m| m.timestamp);
    let range = message_range(&target, through, newest.as_ref());
    client
        .chat_actions()
        .delete_chat(&target, false, Some(range))
        .await
        .map_err(ApiError::internal)?;
    device
        .chats()
        .delete_chat_history(&partition, keys, through, stored_before)
        .await
        .map_err(|e| {
            ApiError::internal(format!(
                "WhatsApp accepted chat deletion but local cleanup failed: {e}"
            ))
        })
}

/// whatsmeow `newMessageRange` with GOWA `lastMessageKey`: the newest stored
/// message's key, or only its time when a group row lacks a usable sender.
fn message_range(
    target: &Jid,
    through: i64,
    newest: Option<&Message>,
) -> proto::sync_action_value::SyncActionMessageRange {
    let mut range = proto::sync_action_value::SyncActionMessageRange::default();
    range.last_message_timestamp = Some(through);
    if let Some(key) = newest.and_then(|m| message_key(target, m)) {
        let mut message = proto::sync_action_value::SyncActionMessage::default();
        message.key = MessageField::some(key);
        message.timestamp = Some(through);
        range.messages = vec![message];
    }
    range
}

fn message_key(target: &Jid, newest: &Message) -> Option<proto::MessageKey> {
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(target.to_string());
    key.from_me = Some(newest.is_from_me);
    key.id = Some(newest.id.clone());
    if !newest.is_from_me && !is_user_server(target.server) {
        // Legacy group rows can hold the group itself instead of the sender.
        let participant: Jid = newest.sender.parse().ok()?;
        if participant.user.is_empty() || !is_user_server(participant.server) {
            return None;
        }
        key.participant = Some(participant.to_string());
    }
    Some(key)
}

/// GOWA `isUserSenderServer` (whatsapp-rust has no legacy `c.us` server).
fn is_user_server(server: Server) -> bool {
    matches!(server, Server::Pn | Server::Lid | Server::Messenger)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_validation_matches_gowa() {
        let req = |muted, duration_seconds| MuteRequest {
            muted,
            duration_seconds,
        };
        assert!(validate_mute("628@s.whatsapp.net", &req(Some(true), 28_800)).is_ok());
        assert!(validate_mute("628@s.whatsapp.net", &req(Some(false), 0)).is_ok());
        assert_eq!(
            validate_mute("628@s.whatsapp.net", &req(None, 0))
                .unwrap_err()
                .message,
            "muted: is required."
        );
        assert_eq!(
            validate_mute("628@s.whatsapp.net", &req(Some(true), 60))
                .unwrap_err()
                .message,
            "duration_seconds must be one of: 28800 (8h), 604800 (1 week), 0 (always)"
        );
    }

    #[test]
    fn delete_accepts_people_lids_and_groups() {
        for ok in [
            "628123@s.whatsapp.net",
            "123@lid",
            "120363@g.us",
            "628-1600000000@g.us",
        ] {
            assert!(validate_delete(ok).is_ok(), "{ok}");
        }
        for bad in [
            "0628@s.whatsapp.net",
            "status@broadcast",
            "1@newsletter",
            "628",
        ] {
            assert_eq!(
                validate_delete(bad).unwrap_err().message,
                "chat_jid: must be in a valid format.",
                "{bad}"
            );
        }
        assert_eq!(
            validate_delete("").unwrap_err().message,
            "chat_jid: cannot be blank."
        );
    }

    fn stored(id: &str, sender: &str, from_me: bool) -> Message {
        Message {
            id: id.into(),
            sender: sender.into(),
            is_from_me: from_me,
            timestamp: 100,
            ..Default::default()
        }
    }

    #[test]
    fn range_keys_the_newest_message() {
        let person: Jid = "628@s.whatsapp.net".parse().unwrap();
        let group: Jid = "120363@g.us".parse().unwrap();

        let range = message_range(
            &person,
            100,
            Some(&stored("A", "628@s.whatsapp.net", false)),
        );
        assert_eq!(range.last_message_timestamp, Some(100));
        let key = range.messages[0].key.as_option().unwrap();
        assert_eq!(key.remote_jid.as_deref(), Some("628@s.whatsapp.net"));
        assert_eq!((key.id.as_deref(), key.from_me), (Some("A"), Some(false)));
        assert!(key.participant.is_none());

        let range = message_range(&group, 100, Some(&stored("B", "999@lid", false)));
        let key = range.messages[0].key.as_option().unwrap();
        assert_eq!(key.participant.as_deref(), Some("999@lid"));

        // A group row without a usable sender keeps only the time.
        let range = message_range(&group, 100, Some(&stored("C", "120363@g.us", false)));
        assert!(range.messages.is_empty());
        // No stored message: the deletion time alone.
        let range = message_range(&person, 42, None);
        assert_eq!(range.last_message_timestamp, Some(42));
        assert!(range.messages.is_empty());
    }
}
