//! GOWA `DeviceMiddleware`: resolve the target slot from the `X-Device-Id`
//! header (URL-decoded), then `?device_id`, else the only slot.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::{AppState, auth::AuthPrincipal};
use crate::{device::DeviceInstance, error::ApiError};

pub const DEVICE_ID_HEADER: &str = "X-Device-Id";

/// Request extension set by [`resolve`].
#[derive(Clone)]
pub struct Device(pub Arc<DeviceInstance>);

pub async fn resolve(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let mut requested = req
        .headers()
        .get(DEVICE_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|v| decode_device_header(v.trim(), !is_blast(req.uri().path())))
        .unwrap_or_default();
    if requested.is_empty() {
        requested = query_param(req.uri().query(), "device_id").unwrap_or_default();
    }

    let principal = req.extensions().get::<AuthPrincipal>().cloned();
    if let Some(AuthPrincipal::Device { device_id, .. }) = &principal {
        let target = if requested.is_empty() {
            device_id.as_str()
        } else {
            requested.as_str()
        };
        match state.devices.resolve(target).await {
            Ok(device) if device.id() == device_id => {
                req.extensions_mut().insert(Device(device));
                return next.run(req).await;
            }
            Ok(_) => {
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "ACCESS_DENIED",
                    "API key is not authorized for this device",
                )
                .into_response();
            }
            Err(error) => return error.into_response(),
        }
    }

    match state.devices.resolve(&requested).await {
        Ok(device) => {
            if device.has_api_key() {
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "ACCESS_DENIED",
                    "this device requires its Device API key",
                )
                .into_response();
            }
            req.extensions_mut().insert(Device(device));
            next.run(req).await
        }
        Err(error) => error.into_response(),
    }
}

fn is_blast(path: &str) -> bool {
    path.strip_prefix("/send/blasts")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// GOWA `url.QueryUnescape` of `X-Device-Id`: clients form-encode spaces as
/// `+`, so a literal plus must be sent as `%2B` (v10.3.0). An undecodable
/// value is used as sent.
///
/// The Blast routes read a raw `+` literally (`plus_is_space` = false).
fn decode_device_header(v: &str, plus_is_space: bool) -> String {
    let encoded = if plus_is_space {
        v.replace('+', " ")
    } else {
        v.to_owned()
    };
    percent_encoding::percent_decode_str(&encoded)
        .decode_utf8()
        .map(|d| d.into_owned())
        .unwrap_or_else(|_| v.to_owned())
}

pub fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    query?
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| {
            percent_encoding::percent_decode_str(&v.replace('+', " "))
                .decode_utf8_lossy()
                .trim()
                .to_owned()
        })
}
