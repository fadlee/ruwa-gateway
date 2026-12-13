//! Stored media download (`GET /message/{id}/download`).

use serde::Serialize;

use super::{
    forward::{download_stored, resolve_direct_path},
    require, stored, target,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    wa::jid,
};

#[derive(Debug, Default, Serialize)]
pub struct DownloadResponse {
    pub message_id: String,
    pub status: String,
    pub media_type: String,
    pub filename: String,
    pub file_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_url: String,
    pub file_size: i64,
}

/// GOWA `DownloadMedia`: save this device's copy of the media under
/// `<media_dir>/<phone>/<YYYY-MM-DD>/<unix>-<uuid><ext>`.
pub async fn download(
    device: &DeviceInstance,
    message_id: &str,
    phone: &str,
    media_dir: &std::path::Path,
    account_validation: bool,
) -> ApiResult<DownloadResponse> {
    let phone = jid::sanitize_phone(phone);
    require(&[("message_id", message_id), ("phone", &phone)])?;
    let (client, chat) = target(device, &phone, account_validation).await?;
    let message = stored(device, &chat, message_id)
        .await
        .map_err(|e| ApiError::internal(format!("message not found: {}", e.message)))?
        .ok_or_else(|| {
            ApiError::internal(format!(
                "message with ID {message_id} not found in chat {chat} for current device"
            ))
        })?;
    if message.media_type.is_empty()
        || resolve_direct_path(&message.direct_path, &message.url).is_empty()
    {
        return Err(ApiError::internal(format!(
            "message {message_id} does not contain downloadable media"
        )));
    }

    let phone_dir: String = message
        .chat_jid
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    let day = chrono::DateTime::from_timestamp(message.timestamp, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string();
    let dir = media_dir.join(phone_dir).join(day);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| ApiError::internal(format!("failed to create directory: {e}")))?;

    let (bytes, mime) = download_stored(&client, &message).await?;
    let filename = if message.media_type == "document" {
        message.filename.as_str()
    } else {
        ""
    };
    let name = format!(
        "{}-{}{}",
        crate::device::now(),
        uuid::Uuid::new_v4(),
        crate::media::extension_for(filename, &mime)
    );
    let path = dir.join(&name);
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| ApiError::internal(format!("failed to download media: {e}")))?;
    let file_path = path.to_string_lossy().into_owned();
    Ok(DownloadResponse {
        message_id: message_id.to_owned(),
        status: format!("Media downloaded successfully to {file_path}"),
        media_type: message.media_type,
        filename: name,
        file_path,
        file_url: String::new(),
        file_size: bytes.len() as i64,
    })
}
