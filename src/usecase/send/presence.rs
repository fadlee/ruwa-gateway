//! Account presence and chat typing indicator sends.

use serde::Deserialize;

use super::{
    SendResponse,
    media::{SendSettings, prologue},
    must_login, required, validate_phone_number,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::chat,
    wa::jid,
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

/// `POST /send/chat-presence` (GOWA `SendChatPresence`): typing indicator.
pub async fn send_chat_presence(
    device: &DeviceInstance,
    mut req: ChatPresenceRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone), ("action", &req.action)])?;
    if !matches!(req.action.as_str(), "start" | "stop") {
        chat::ozzo([("action", "must be a valid value".to_owned())].into())?;
    }
    validate_phone_number(&req.phone)?;
    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let (message_id, verb) = if req.action == "start" {
        client
            .chatstate()
            .send_composing(&recipient)
            .await
            .map_err(ApiError::internal)?;
        ("chat-presence-start", "start")
    } else {
        client
            .chatstate()
            .send_paused(&recipient)
            .await
            .map_err(ApiError::internal)?;
        ("chat-presence-stop", "stop")
    };
    Ok(SendResponse {
        message_id: message_id.into(),
        status: format!("Send chat presence {verb} typing success {}", req.phone),
        ..Default::default()
    })
}
