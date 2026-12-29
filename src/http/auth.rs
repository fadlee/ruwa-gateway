//! HTTP Basic auth and per-device Bearer API keys (`gowa_dev_...`),
//! matching GOWA's `APP_BASIC_AUTH` and v10.10.0 Device API keys.
//!
//! WebSocket endpoints (`/ws`, `/call/audio`) also accept:
//! - `?authorization=<base64(user:pass)>` for Basic Auth,
//! - `Sec-WebSocket-Protocol: gowa.device, <api_key>` for Device API keys.

use axum::{
    extract::{Request, State},
    http::{
        StatusCode,
        header::{AUTHORIZATION, SEC_WEBSOCKET_PROTOCOL, WWW_AUTHENTICATE},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::AppState;
use crate::config::Credential;

/// Authenticated caller attached as a request extension.
#[derive(Debug, Clone)]
pub enum AuthPrincipal {
    Admin,
    Device {
        device_id: String,
        scopes: Vec<String>,
    },
}

pub fn hash_api_key(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    hex::encode(digest)
}

pub async fn basic_auth(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let is_ws = path.ends_with("/ws") || path.ends_with("/call/audio");

    // 1. Check Bearer Device API key (or WS subprotocol `gowa.device, <key>`).
    let bearer = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let ws_key = if is_ws && bearer.is_none() {
        req.headers()
            .get(SEC_WEBSOCKET_PROTOCOL)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| {
                let mut parts = raw.split(',').map(str::trim);
                if parts.next()? == "gowa.device" {
                    parts.next().filter(|s| !s.is_empty()).map(str::to_owned)
                } else {
                    None
                }
            })
    } else {
        None
    };

    if let Some(key) = bearer.or(ws_key) {
        let hash = hash_api_key(&key);
        if let Some(device) = state.devices.find_by_api_key_hash(&hash).await {
            req.extensions_mut().insert(AuthPrincipal::Device {
                device_id: device.id().to_owned(),
                scopes: device.api_key_scopes(),
            });
            return next.run(req).await;
        }
        return unauthorized();
    }

    // 2. No global credentials configured: open loopback development mode.
    if state.credentials.is_empty() {
        req.extensions_mut().insert(AuthPrincipal::Admin);
        return next.run(req).await;
    }

    let from_header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .map(str::to_owned);
    let from_query = || {
        if !is_ws {
            return None;
        }
        req.uri().query().and_then(|q| {
            q.split('&')
                .filter_map(|kv| kv.split_once('='))
                .find(|(k, _)| *k == "authorization")
                .map(|(_, v)| {
                    percent_encoding::percent_decode_str(v)
                        .decode_utf8_lossy()
                        .into_owned()
                })
        })
    };

    let token = from_header.or_else(from_query);
    if token
        .as_deref()
        .is_some_and(|t| is_valid(t, &state.credentials))
    {
        req.extensions_mut().insert(AuthPrincipal::Admin);
        next.run(req).await
    } else {
        unauthorized()
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(
            WWW_AUTHENTICATE,
            r#"Basic realm="Restricted", charset="UTF-8""#,
        )],
        "Unauthorized",
    )
        .into_response()
}

fn is_valid(token: &str, creds: &[Credential]) -> bool {
    let Ok(decoded) = STANDARD.decode(token.trim()) else {
        return false;
    };
    let Some((user, pass)) = std::str::from_utf8(&decoded)
        .ok()
        .and_then(|s| s.split_once(':'))
    else {
        return false;
    };
    // GOWA looks the user up, then compares the password in constant time.
    creds
        .iter()
        .find(|c| c.user == user)
        .is_some_and(|c| bool::from(c.pass.as_bytes().ct_eq(pass.as_bytes())))
}
