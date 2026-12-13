//! `POST /call/reject` (GOWA `usecase/call.go`).

use serde::{Deserialize, Serialize};

use super::send::must_login;
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    events::app_rfc3339,
    http::pagination::{Page, Pagination},
    storage::call_log::CallLogStore,
    wa::jid,
};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RejectCallRequest {
    pub caller_jid: String,
    pub call_id: String,
}

#[derive(Debug, Serialize)]
pub struct CallMetadata {
    pub call_id: String,
    pub auto_rejected: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote_platform: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote_version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group_jid: String,
}

#[derive(Debug, Serialize)]
pub struct CallLogInfo {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub call_metadata: CallMetadata,
}

pub async fn list_call_logs(
    store: &CallLogStore,
    device: &DeviceInstance,
    chat_jid: Option<&str>,
    limit: i64,
    offset: i64,
) -> ApiResult<Page<CallLogInfo>> {
    let (rows, total) = store
        .list(device.id(), chat_jid, limit, offset)
        .await
        .map_err(ApiError::internal)?;
    let data = rows
        .into_iter()
        .map(|r| CallLogInfo {
            id: r.id,
            chat_jid: r.chat_jid,
            sender_jid: r.sender_jid,
            timestamp: app_rfc3339(r.timestamp),
            is_from_me: r.is_from_me,
            call_metadata: CallMetadata {
                call_id: r.call_id,
                auto_rejected: r.auto_rejected,
                remote_platform: r.remote_platform,
                remote_version: r.remote_version,
                group_jid: r.group_jid,
            },
        })
        .collect();
    Ok(Page {
        data,
        pagination: Pagination {
            limit,
            offset,
            total,
        },
    })
}

pub async fn reject_call(device: &DeviceInstance, req: RejectCallRequest) -> ApiResult<()> {
    let (caller, call_id) = (req.caller_jid.trim(), req.call_id.trim());
    let mut errors = std::collections::BTreeMap::new();
    if caller.is_empty() {
        errors.insert("caller_jid", "cannot be blank".to_owned());
    }
    if call_id.is_empty() {
        errors.insert("call_id", "cannot be blank".to_owned());
    }
    super::chat::ozzo(errors)?;
    let client = must_login(device)?;
    let caller = jid::parse_jid(caller).map_err(ApiError::internal)?;
    let voip = client.voip();
    let reject = voip.reject_call(call_id, &caller, &caller);
    match tokio::time::timeout(std::time::Duration::from_secs(10), reject).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(ApiError::internal(format!("failed to reject call: {e}"))),
        Err(_) => Err(ApiError::internal(
            "failed to reject call: context deadline exceeded",
        )),
    }
}
