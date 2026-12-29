//! Account presence and chat typing indicator sends.

use serde::Deserialize;

use super::{SendResponse, must_login, required, validate_phone_number};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::chat,
    wa::{
        jid,
        sdk::{Jid, prelude::Client},
    },
};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct PresenceRequest {
    #[serde(rename = "type")]
    pub kind: String,
}

/// `POST /send/presence` (GOWA `SendPresence`).
pub async fn send_presence(
    device: &DeviceInstance,
    req: PresenceRequest,
) -> ApiResult<SendResponse> {
    if !matches!(req.kind.as_str(), "available" | "unavailable") {
        chat::ozzo([("type", "must be a valid value".to_owned())].into())?;
    }
    let client = must_login(device)?;
    let result = if req.kind == "available" {
        client.presence().set_available().await
    } else {
        client.presence().set_unavailable().await
    };
    result.map_err(ApiError::internal)?;
    Ok(SendResponse {
        message_id: "presence".into(),
        status: format!("Send presence success {}", req.kind),
        ..Default::default()
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChatPresenceRequest {
    pub phone: String,
    pub action: String,
}

/// GOWA `chatPresenceRecipient` (v10.7.0): unlike a message, a typing
/// indicator goes to the JID as given, so a phone number known to have a LID
/// gets the LID. Explicit LIDs and group JIDs stay unchanged; no lookup.
async fn chat_presence_recipient(client: &Client, phone: &str) -> ApiResult<Jid> {
    let parsed = jid::parse_jid(phone).map_err(ApiError::internal)?;
    Ok(presence_target(parsed, |pn| async move {
        client
            .get_lid_pn_entry(&pn)
            .await
            .ok()
            .flatten()
            .map(|entry| Jid::lid(&*entry.lid))
    })
    .await)
}

/// The known LID of a phone JID, else the JID itself.
async fn presence_target<F, Fut>(parsed: Jid, lid_for: F) -> Jid
where
    F: FnOnce(Jid) -> Fut,
    Fut: std::future::Future<Output = Option<Jid>>,
{
    if !jid::is_pn_user(&parsed) {
        return parsed;
    }
    lid_for(parsed.to_non_ad()).await.unwrap_or(parsed)
}

/// `POST /send/chat-presence` (GOWA `SendChatPresence`): typing indicator.
pub async fn send_chat_presence(
    device: &DeviceInstance,
    mut req: ChatPresenceRequest,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone), ("action", &req.action)])?;
    if !matches!(req.action.as_str(), "start" | "recording" | "stop") {
        chat::ozzo([("action", "must be a valid value".to_owned())].into())?;
    }
    validate_phone_number(&req.phone)?;
    let client = must_login(device)?;
    let recipient = chat_presence_recipient(&client, &req.phone).await?;
    let (message_id, verb, what) = match req.action.as_str() {
        "start" => {
            client
                .chatstate()
                .send_composing(&recipient)
                .await
                .map_err(ApiError::internal)?;
            ("chat-presence-start", "start", "typing")
        }
        "recording" => {
            client
                .chatstate()
                .send_recording(&recipient)
                .await
                .map_err(ApiError::internal)?;
            ("chat-presence-recording", "recording", "recording")
        }
        _ => {
            client
                .chatstate()
                .send_paused(&recipient)
                .await
                .map_err(ApiError::internal)?;
            ("chat-presence-stop", "stop", "typing")
        }
    };
    Ok(SendResponse {
        message_id: message_id.into(),
        status: format!("Send chat presence {verb} {what} success {}", req.phone),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn target(raw: &str) -> String {
        let known =
            |pn: Jid| async move { (pn.user.as_str() == "628123").then(|| Jid::lid("100200300")) };
        presence_target(raw.parse().unwrap(), known)
            .await
            .to_string()
    }

    #[tokio::test]
    async fn chat_presence_prefers_known_lid() {
        // GOWA v10.7.0 `chatPresenceRecipient`.
        assert_eq!(target("628123@s.whatsapp.net").await, "100200300@lid");
        assert_eq!(
            target("628999@s.whatsapp.net").await,
            "628999@s.whatsapp.net"
        );
        assert_eq!(target("555@lid").await, "555@lid");
        assert_eq!(target("1203@g.us").await, "1203@g.us");
    }
}
