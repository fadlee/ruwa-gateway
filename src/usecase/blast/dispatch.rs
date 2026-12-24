//! The production [`Backend`]: sends a recipient through the same `send_*`
//! functions the REST endpoints use.

use std::{sync::Arc, time::Duration};

use super::{
    Attempt, Backend, Stage, assets,
    attempt::{ATTEMPT, held},
};
use crate::{
    device::{DeviceInstance, DeviceManager},
    error::{ApiError, ApiResult},
    storage::blast::{Blast, Recipient},
    usecase::send::{
        self, FileRequest, ImageRequest, MessageRequest, PINNED, Pinned, SendSettings, VideoRequest,
    },
};

pub const ATTACHMENT_CODE: &str = "BLAST_ATTACHMENT";
/// Same budget GOWA gives one recipient.
const SEND_TIMEOUT: Duration = Duration::from_secs(120);

pub struct DeviceBackend {
    pub devices: Arc<DeviceManager>,
}

async fn run(device: Arc<DeviceInstance>, blast: Blast, row: Recipient) -> ApiResult<()> {
    let settings = SendSettings::GOWA;
    let (phone, caption) = (row.phone, row.message);
    if blast.message_type == "text" {
        let req = MessageRequest {
            phone,
            message: caption,
            ..Default::default()
        };
        send::send_text(&device, req, settings.lookup_recipient).await?;
        return Ok(());
    }
    let file = assets::load(&blast.asset_json).await.map_err(|error| {
        ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            ATTACHMENT_CODE,
            error.to_string(),
        )
    })?;
    match blast.message_type.as_str() {
        "image" => {
            let req = ImageRequest {
                phone,
                caption,
                ..Default::default()
            };
            send::send_image(&device, req, Some(file), settings).await?;
        }
        "video" => {
            let req = VideoRequest {
                phone,
                caption,
                ..Default::default()
            };
            send::send_video(&device, req, Some(file), settings).await?;
        }
        _ => {
            let req = FileRequest {
                phone,
                caption,
                ..Default::default()
            };
            send::send_file(&device, req, Some(file), settings).await?;
        }
    }
    Ok(())
}

impl Backend for DeviceBackend {
    async fn account(&self, device_id: &str) -> Option<String> {
        let device = self.devices.get(device_id).await?;
        if device.is_connected() && device.is_logged_in() {
            device.jid()
        } else {
            None
        }
    }

    async fn new_message_id(&self, device_id: &str) -> String {
        send::new_message_id(&self.devices, device_id).await
    }

    async fn send(&self, blast: &Blast, row: &Recipient, attempt: Attempt) -> ApiResult<()> {
        let device = self.devices.get(&blast.device_id).await;
        // The slot may have been paired to another account since the claim.
        let Some(device) = device.filter(|d| d.jid().as_ref() == Some(&blast.account)) else {
            return Err(ApiError::not_connected());
        };
        let pinned = Pinned {
            message_id: row.message_id.clone(),
            poll_secret: None,
        };
        let send = run(device.clone(), blast.clone(), row.clone());
        // Its own task: a panic must not take the worker's bookkeeping down.
        let mut task = tokio::spawn(PINNED.scope(pinned, ATTEMPT.scope(attempt.clone(), send)));
        let result = match tokio::time::timeout(SEND_TIMEOUT, &mut task).await {
            Ok(Ok(result)) => result,
            Ok(Err(join)) => Err(ApiError::internal(format!("blast send panicked: {join}"))),
            Err(_) => {
                // Stop it before the caller reads how far it got.
                task.abort();
                let _ = task.await;
                Err(ApiError::internal("context deadline exceeded"))
            }
        };
        // A lookup or upload cut off by a disconnect sent nothing: keep the row.
        match result {
            Err(error)
                if attempt.stage() == Stage::Preparing
                    && error.status.is_server_error()
                    && error.code != ATTACHMENT_CODE
                    && !device.is_connected() =>
            {
                Err(held())
            }
            result => result,
        }
    }
}
