//! `/message/{id}/*` logic (GOWA `usecase/message.go`,
//! `validations/message_validation.go`). Forward and download live in
//! [`forward`] and [`download`].

mod download;
mod forward;
mod poll_vote;
mod update;

pub use download::{DownloadResponse, download};
pub use forward::{
    ForwardRequest, downloadable_message, forward, is_forwardable, resolve_direct_path,
    validate_scheduled_forward,
};
pub use poll_vote::{PollVoteRequest, poll_vote};
pub use update::{contains_link_token, update};

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    storage::chat::Message,
    usecase::send::{must_login, resolve_recipient, server_time},
    wa::{
        Jid, Server, jid, proto,
        sdk::{
            MessageRef, prelude::Client, send::RevokeType, wacore::types::message_ref::MessageId,
        },
    },
};

/// GOWA `domains/message.GenericResponse` (`message_id` always present).
#[derive(Debug, Default, Serialize)]
pub struct GenericResponse {
    pub message_id: String,
    pub status: String,
}

/// Body of revoke/delete/read/played/star/download: only `phone`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PhoneRequest {
    pub phone: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ReactionRequest {
    pub phone: String,
    pub emoji: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpdateRequest {
    pub phone: String,
    pub message: String,
    pub link: String,
    pub media_type: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PinMessageRequest {
    pub phone: String,
    pub duration: Option<u32>,
}

/// `POST /message/{message_id}/pin` (GOWA v10).
pub async fn pin_message(
    device: &DeviceInstance,
    message_id: &str,
    req: PinMessageRequest,
) -> ApiResult<GenericResponse> {
    let message_id = message_id.trim();
    let phone = jid::sanitize_phone(&req.phone);
    let mut errors = BTreeMap::new();
    if message_id.is_empty() {
        errors.insert("message_id", "cannot be blank".into());
    }
    if phone.is_empty() {
        errors.insert("phone", "cannot be blank".into());
    }
    let duration = match req.duration.unwrap_or(604_800) {
        86_400 => crate::wa::sdk::send::PinDuration::Hours24,
        604_800 => crate::wa::sdk::send::PinDuration::Days7,
        2_592_000 => crate::wa::sdk::send::PinDuration::Days30,
        _ => {
            errors.insert("duration", "must be 86400, 604800, or 2592000".into());
            crate::wa::sdk::send::PinDuration::Days7
        }
    };
    super::chat::ozzo(errors)?;
    let client = must_login(device)?;
    let chat = resolve_recipient(&client, &phone).await?;
    let stored = device
        .chats()
        .get_message(&device.storage_partition(), message_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("message not found in chat storage"))?;
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(chat.to_string());
    key.id = Some(message_id.to_owned());
    key.from_me = Some(stored.is_from_me);
    if chat.server == Server::Group && !stored.is_from_me && !stored.sender.is_empty() {
        key.participant = Some(stored.sender);
    }
    let res = client
        .pin_message_raw(chat, key, duration)
        .await
        .map_err(ApiError::internal)?;
    Ok(GenericResponse {
        message_id: res.message_id.to_string(),
        status: "Message pinned successfully".into(),
    })
}

/// `POST /message/{message_id}/unpin` (GOWA v10).
pub async fn unpin_message(
    device: &DeviceInstance,
    message_id: &str,
    req: PhoneRequest,
) -> ApiResult<GenericResponse> {
    let message_id = message_id.trim();
    let phone = jid::sanitize_phone(&req.phone);
    let mut errors = BTreeMap::new();
    if message_id.is_empty() {
        errors.insert("message_id", "cannot be blank".into());
    }
    if phone.is_empty() {
        errors.insert("phone", "cannot be blank".into());
    }
    super::chat::ozzo(errors)?;
    let client = must_login(device)?;
    let chat = resolve_recipient(&client, &phone).await?;
    let stored = device
        .chats()
        .get_message(&device.storage_partition(), message_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("message not found in chat storage"))?;
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(chat.to_string());
    key.id = Some(message_id.to_owned());
    key.from_me = Some(stored.is_from_me);
    if chat.server == Server::Group && !stored.is_from_me && !stored.sender.is_empty() {
        key.participant = Some(stored.sender);
    }
    let res = client
        .unpin_message_raw(chat, key)
        .await
        .map_err(ApiError::internal)?;
    Ok(GenericResponse {
        message_id: res.message_id.to_string(),
        status: "Message unpinned successfully".into(),
    })
}

/// ozzo `ValidateStruct` errors, keys sorted: `"a: msg; b: msg."`.
pub(crate) fn ozzo(errors: BTreeMap<&str, &str>) -> ApiResult<()> {
    if errors.is_empty() {
        return Ok(());
    }
    let joined = errors
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("; ");
    Err(ApiError::validation(format!("{joined}.")))
}

pub(super) fn require(fields: &[(&'static str, &str)]) -> ApiResult<()> {
    ozzo(
        fields
            .iter()
            .filter(|(_, v)| v.trim().is_empty())
            .map(|(k, _)| (*k, "cannot be blank"))
            .collect(),
    )
}

/// `MustLogin` + `ValidateJidWithLogin` on the (sanitised) phone.
pub(super) async fn target(device: &DeviceInstance, phone: &str) -> ApiResult<(Arc<Client>, Jid)> {
    let client = must_login(device)?;
    let jid = resolve_recipient(&client, phone).await?;
    Ok((client, jid))
}

/// This device's copy of the message in `chat` (GOWA `storedMessageForAction`).
pub(super) async fn stored(
    device: &DeviceInstance,
    chat: &Jid,
    id: &str,
) -> ApiResult<Option<Message>> {
    device
        .chats()
        .get_message_in_chat(
            &device.storage_partition(),
            &chat.to_non_ad().to_string(),
            id,
        )
        .await
        .map_err(ApiError::internal)
}

pub(super) fn own_jid(client: &Client) -> Option<Jid> {
    client.pn().map(|j| j.to_non_ad())
}

/// LID → phone number when the mapping is known.
pub(super) async fn to_pn(client: &Client, jid: Jid) -> Jid {
    if jid.is_lid()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&jid.to_non_ad()).await
    {
        return Jid::pn(&*entry.phone_number);
    }
    jid
}

pub(super) fn msg_id(id: &str) -> ApiResult<MessageId> {
    MessageId::new(id).map_err(ApiError::internal)
}

/// whatsmeow `BuildMessageKey`: from me unless a different sender is
/// given; the participant only outside 1:1 chats.
pub(super) fn message_key(
    client: &Client,
    chat: &Jid,
    sender: Option<&Jid>,
    id: &str,
) -> proto::MessageKey {
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(chat.to_string());
    key.id = Some(id.to_owned());
    key.from_me = Some(true);
    if let Some(sender) = sender {
        let own_pn = client.pn().map(|j| j.user.to_string());
        let own_lid = client.lid().map(|j| j.user.to_string());
        let is_own =
            Some(sender.user.to_string()) == own_pn || Some(sender.user.to_string()) == own_lid;
        if !sender.user.is_empty() && !is_own {
            key.from_me = Some(false);
            if !matches!(chat.server, Server::Pn | Server::Lid | Server::Messenger) {
                key.participant = Some(sender.to_non_ad().to_string());
            }
        }
    }
    key
}

/// Sender of a stored incoming message, else `None` (= from me).
pub(super) fn incoming_sender(message: Option<&Message>) -> Option<Jid> {
    let m = message?;
    if m.is_from_me || m.sender.is_empty() {
        return None;
    }
    jid::parse_jid(&m.sender).ok()
}

/// GOWA `ReactMessage`.
pub async fn react(
    device: &DeviceInstance,
    message_id: &str,
    mut req: ReactionRequest,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    let (client, chat) = target(device, &req.phone).await?;
    let message = match stored(device, &chat, message_id).await {
        Ok(m) => m,
        Err(error) => {
            tracing::warn!(id = message_id, error = %error.message, "reaction lookup failed, assuming sent by me");
            None
        }
    };
    let sender = incoming_sender(message.as_ref());
    let key = message_key(&client, &chat, sender.as_ref(), message_id);
    let sent = client
        .send_reaction_raw(chat, key, &req.emoji)
        .await
        .map_err(super::send::send_error)?;
    Ok(GenericResponse {
        message_id: sent.message_id.to_string(),
        status: format!(
            "Reaction sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RevokeRequest {
    pub phone: String,
    /// Revoke a group status when the message may no longer be in chat storage (GOWA v10.12.0).
    pub as_group_status: bool,
}

fn stored_is_group_status(msg: Option<&crate::storage::chat::Message>) -> bool {
    msg.and_then(|m| serde_json::from_str::<serde_json::Value>(&m.context_metadata).ok())
        .and_then(|v| v.get("is_group_status").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

/// GOWA `RevokeMessage`: a stored incoming message is revoked as group
/// admin; anything else as its sender. The stored copy is then deleted.
pub async fn revoke(
    device: &DeviceInstance,
    message_id: &str,
    mut req: RevokeRequest,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    if req.as_group_status && !req.phone.ends_with("@g.us") {
        return Err(ApiError::validation("as_group_status requires a group JID"));
    }
    let (client, chat) = target(device, &req.phone).await?;
    let message = stored(device, &chat, message_id).await.unwrap_or_else(|e| {
        tracing::warn!(id = message_id, error = %e.message, "revoke lookup failed, assuming self-revoke");
        None
    });
    let is_group_status = match message.as_ref() {
        Some(m) => stored_is_group_status(Some(m)),
        None => req.as_group_status,
    };
    let kind = match incoming_sender(message.as_ref()) {
        Some(sender) => RevokeType::Admin {
            original_sender: to_pn(&client, sender).await,
        },
        None => RevokeType::Sender,
    };
    let sent_id = if is_group_status {
        let mut key = proto::MessageKey::default();
        key.remote_jid = Some(chat.to_string());
        key.id = Some(message_id.to_owned());
        match &kind {
            RevokeType::Sender => {
                key.from_me = Some(true);
            }
            RevokeType::Admin { original_sender } => {
                key.from_me = Some(false);
                key.participant = Some(original_sender.to_string());
            }
            _ => {
                key.from_me = Some(true);
            }
        }
        let mut pm = proto::message::ProtocolMessage::default();
        pm.key = crate::wa::sdk::protobuf::MessageField::some(key);
        pm.r#type = Some(proto::message::protocol_message::Type::Revoke);
        let mut inner = proto::Message::default();
        inner.protocol_message = crate::wa::sdk::protobuf::MessageField::some(pm);
        let wrapped = crate::wa::message::wrap_group_status(inner);
        client
            .send_message(chat.clone(), wrapped)
            .await
            .map_err(super::send::send_error)?
            .message_id
            .to_string()
    } else {
        client
            .revoke_message_raw(chat.clone(), message_id, kind)
            .await
            .map_err(super::send::send_error)?
            .message_id
            .to_string()
    };
    delete_stored(device, &chat, message_id).await?;
    Ok(GenericResponse {
        message_id: sent_id,
        status: format!(
            "Revoke success {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
    })
}

async fn delete_stored(device: &DeviceInstance, chat: &Jid, id: &str) -> ApiResult<()> {
    device
        .chats()
        .delete_message(
            &device.storage_partition(),
            &chat.to_non_ad().to_string(),
            id,
        )
        .await
        .map_err(|e| {
            ApiError::internal(format!(
                "WhatsApp action succeeded, but failed to delete local message {id}: {e}"
            ))
        })
}

/// `from_me` and author of a message for app-state actions: the stored
/// copy when there is one, else GOWA's heuristic (ids longer than 22
/// characters come from other clients).
async fn action_scope(
    device: &DeviceInstance,
    client: &Client,
    chat: &Jid,
    id: &str,
) -> (bool, Option<Jid>) {
    match stored(device, chat, id).await.ok().flatten() {
        Some(m) if m.is_from_me => (true, None),
        Some(m) => (
            false,
            jid::parse_jid(&m.sender).ok().or_else(|| own_jid(client)),
        ),
        None if id.len() > 22 => (
            false,
            if jid::is_group(chat) {
                own_jid(client)
            } else {
                None
            },
        ),
        None => (true, None),
    }
}

/// GOWA `DeleteMessage`: delete for me (app state), then the stored copy.
pub async fn delete_for_me(
    device: &DeviceInstance,
    message_id: &str,
    mut req: PhoneRequest,
) -> ApiResult<()> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    let (client, chat) = target(device, &req.phone).await?;
    let (from_me, sender) = action_scope(device, &client, &chat, message_id).await;
    let target = MessageRef::new(&chat, msg_id(message_id)?, sender.as_ref(), from_me)
        .map_err(ApiError::internal)?;
    client
        .chat_actions()
        .delete_message_for_me(&target, true, Some(chrono::Utc::now().timestamp_millis()))
        .await
        .map_err(ApiError::internal)?;
    delete_stored(device, &chat, message_id).await
}

/// GOWA `StarMessage` (app-state star/unstar).
pub async fn star(
    device: &DeviceInstance,
    message_id: &str,
    mut req: PhoneRequest,
    starred: bool,
) -> ApiResult<()> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    let (client, chat) = target(device, &req.phone).await?;
    let chat = chat.to_non_ad();
    let (from_me, sender) = action_scope(device, &client, &chat, message_id).await;
    let target = MessageRef::new(&chat, msg_id(message_id)?, sender.as_ref(), from_me)
        .map_err(ApiError::internal)?;
    let actions = client.chat_actions();
    if starred {
        actions.star_message(&target).await
    } else {
        actions.unstar_message(&target).await
    }
    .map_err(ApiError::internal)
}

/// GOWA `MarkAsRead`. Group receipts name the original sender, which must
/// be stored for this device.
pub async fn mark_read(
    device: &DeviceInstance,
    message_id: &str,
    mut req: PhoneRequest,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    let (client, chat) = target(device, &req.phone).await?;
    let mut sender = None;
    if jid::is_group(&chat) {
        let message = stored(device, &chat, message_id)
            .await
            .map_err(|e| {
                ApiError::internal(format!(
                    "failed to resolve message {message_id}: {}",
                    e.message
                ))
            })?
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "message with ID {message_id} not found for current device and chat {}",
                    chat.to_non_ad()
                ))
            })?;
        if !message.is_from_me {
            if message.sender.is_empty() {
                return Err(ApiError::internal(format!(
                    "sender is missing for group message {message_id}"
                )));
            }
            let parsed = jid::parse_jid(&message.sender).map_err(|e| {
                ApiError::internal(format!(
                    "failed to parse sender for message {message_id}: {e}"
                ))
            })?;
            let jid = to_pn(&client, parsed.to_non_ad()).await.to_non_ad();
            if jid.user.is_empty()
                || !matches!(jid.server, Server::Pn | Server::Lid | Server::Messenger)
            {
                return Err(ApiError::internal(format!(
                    "invalid sender JID {jid} for group message {message_id}"
                )));
            }
            sender = Some(jid);
        } else {
            sender = own_jid(&client);
        }
    }
    client
        .mark_as_read(&chat, sender.as_ref(), &[message_id])
        .await
        .map_err(ApiError::internal)?;
    Ok(GenericResponse {
        message_id: message_id.to_owned(),
        status: format!("Mark as read success {message_id}"),
    })
}

/// GOWA `MarkAsPlayed`: only stored incoming audio in this chat.
pub async fn mark_played(
    device: &DeviceInstance,
    message_id: &str,
    mut req: PhoneRequest,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    let (client, chat) = target(device, &req.phone).await?;
    let message = device
        .chats()
        .get_message(&device.storage_partition(), message_id)
        .await
        .map_err(|e| ApiError::internal(format!("failed to resolve message {message_id}: {e}")))?
        .ok_or_else(|| {
            ApiError::internal(format!(
                "message with ID {message_id} not found for current device"
            ))
        })?;
    let chat_str = chat.to_non_ad().to_string();
    let stored_chat = jid::parse_jid(&message.chat_jid)
        .map(|j| j.to_non_ad().to_string())
        .map_err(|e| {
            ApiError::internal(format!(
                "failed to parse chat for message {message_id}: {e}"
            ))
        })?;
    if stored_chat != chat_str {
        return Err(ApiError::validation(format!(
            "message {message_id} does not belong to chat {chat_str}"
        )));
    }
    if message.media_type != "audio" && message.media_type != "ptt" {
        return Err(ApiError::validation(format!(
            "message {message_id} is not an audio message"
        )));
    }
    if message.is_from_me {
        return Err(ApiError::validation(format!(
            "message {message_id} is not an incoming message"
        )));
    }
    let sender = jid::parse_jid(&message.sender).map_err(|e| {
        ApiError::internal(format!(
            "failed to parse sender for message {message_id}: {e}"
        ))
    })?;
    if jid::is_group(&chat) && sender.user.is_empty() {
        return Err(ApiError::internal(format!(
            "sender is missing for group message {message_id}"
        )));
    }
    let receipt_sender = jid::is_group(&chat).then_some(&sender);
    client
        .mark_as_played(&chat, receipt_sender, &[message_id])
        .await
        .map_err(ApiError::internal)?;
    Ok(GenericResponse {
        message_id: message_id.to_owned(),
        status: format!("Mark as played success {message_id}"),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        forward::{forward_content, forward_message},
        *,
    };

    #[test]
    fn link_tokens_like_gowa() {
        let l = "https://example.com";
        assert!(contains_link_token("https://example.com", l));
        assert!(contains_link_token("Visit (https://example.com).", l));
        assert!(contains_link_token("[label](https://example.com)", l));
        assert!(contains_link_token("see https://example.com, ok", l));
        assert!(!contains_link_token("https://example.com.evil", l));
        assert!(!contains_link_token(
            "https://evil.test/(https://example.com)",
            l
        ));
        assert!(!contains_link_token("?u=https://example.com", l));
        assert!(!contains_link_token("nothing here", l));
    }

    #[test]
    fn forwardable_rows() {
        let m = |media: &str, content: &str| Message {
            media_type: media.into(),
            content: content.into(),
            ..Default::default()
        };
        assert!(is_forwardable(&m("", "hi")));
        assert!(is_forwardable(&m("ptt", "")));
        assert!(!is_forwardable(&m("", "Contact: Bob (62)")));
        assert!(!is_forwardable(&m(
            "",
            "x — https://maps.google.com/?q=1,2"
        )));
        assert!(!is_forwardable(&m("call", "")));
        assert!(!is_forwardable(&m("", "  ")));
        assert_eq!(forward_content(&m("video_note", "")), "🎬 Video");
    }

    #[test]
    fn direct_path_fallback() {
        assert_eq!(resolve_direct_path(" /v/a ", "x"), "/v/a");
        assert_eq!(
            resolve_direct_path("", "https://mmg.whatsapp.net/v/t62/abc?ccb=1&oh=2"),
            "/v/t62/abc?ccb=1&oh=2"
        );
        assert_eq!(resolve_direct_path("", "not a url"), "");
    }

    #[test]
    fn forward_builds_media_with_stored_refs() {
        let m = Message {
            id: "X".into(),
            media_type: "ptt".into(),
            direct_path: "/v/1".into(),
            media_key: Some(vec![1]),
            file_length: 9,
            ..Default::default()
        };
        let msg = forward_message(&m, Some(86400), None).unwrap();
        let a = msg.audio_message.as_option().unwrap();
        assert_eq!(a.ptt, Some(true));
        assert_eq!(a.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));
        assert_eq!(a.file_length, Some(9));
        let ci = a.context_info.as_option().unwrap();
        assert_eq!(
            (ci.is_forwarded, ci.forwarding_score, ci.expiration),
            (Some(true), Some(100), Some(86400))
        );
        let none = Message {
            media_type: "image".into(),
            ..Default::default()
        };
        assert!(forward_message(&none, None, None).is_err());
    }

    #[test]
    fn ozzo_join() {
        assert_eq!(
            require(&[("phone", ""), ("message_id", " ")])
                .unwrap_err()
                .message,
            "message_id: cannot be blank; phone: cannot be blank."
        );
    }
}
