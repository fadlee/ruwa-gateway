//! `/ws` dashboard events and webhook event streaming (GOWA `ui/websocket`, v10.9.0+).
//!
//! - Without `?events=`: broadcasts dashboard `{code, message, result}` frames.
//! - With `?events=message,message.ack` (or `events=*`): streams matching
//!   `WEBHOOK_EVENT` frames for the resolved `device_id`.
//! - Browsers authenticate with `?authorization=<base64(user:pass)>` for Basic Auth,
//!   or `Sec-WebSocket-Protocol: gowa.device, <api_key>` for Device API keys.
//!
//! Client → server: `{"code":"FETCH_DEVICES"}` → broadcast `LIST_DEVICES`.

use std::collections::HashMap;

use axum::{
    Extension, Router,
    extract::{
        Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    http::{AppState, auth::AuthPrincipal, origin::WebSocketOrigin},
    usecase,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/ws", get(upgrade))
}

async fn upgrade(
    State(state): State<AppState>,
    WebSocketOrigin(origin): WebSocketOrigin,
    Query(q): Query<HashMap<String, String>>,
    principal: Option<Extension<AuthPrincipal>>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let Ok(mut ws) = ws else {
        return (StatusCode::UPGRADE_REQUIRED, "Upgrade Required").into_response();
    };
    // GOWA rejects an untrusted browser before the upgrade.
    if let Err(forbidden) = origin {
        return forbidden;
    }
    let principal = principal.map(|Extension(p)| p);
    let device_subprotocol = matches!(principal, Some(AuthPrincipal::Device { .. }));
    if device_subprotocol {
        ws = ws.protocols(["gowa.device"]);
    }

    let events_raw = q
        .get("events")
        .map(String::as_str)
        .unwrap_or_default()
        .trim();
    if events_raw.is_empty() {
        if device_subprotocol {
            return crate::http::scopes::access_denied(
                "events query parameter is required for Device API key WebSocket connections",
            )
            .into_response();
        }
        return ws.on_upgrade(move |socket| serve_dashboard(socket, state));
    }

    let events: Vec<String> = events_raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if events.is_empty() {
        return ws.on_upgrade(move |socket| serve_dashboard(socket, state));
    }

    let requested_device = q.get("device_id").map(|s| s.trim()).unwrap_or_default();
    let (target_device_id, strip_raw, allow_session) = match &principal {
        Some(AuthPrincipal::Device {
            device_id, scopes, ..
        }) => {
            if !scopes.iter().any(|s| s == "whatsapp:read") {
                return (StatusCode::FORBIDDEN, "Forbidden").into_response();
            }
            if !requested_device.is_empty() && requested_device != device_id {
                let resolved = state.devices.resolve(requested_device).await;
                if resolved.ok().as_ref().map(|d| d.id()) != Some(device_id.as_str()) {
                    return (StatusCode::FORBIDDEN, "Forbidden").into_response();
                }
            }
            let allow_session = scopes.iter().any(|s| s == "whatsapp:session");
            (device_id.clone(), true, allow_session)
        }
        _ => {
            if requested_device.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({
                        "code": "DEVICE_ID_REQUIRED",
                        "message": "device_id is required via X-Device-Id header or device_id query"
                    })),
                )
                    .into_response();
            }
            let Ok(device) = state.devices.resolve(requested_device).await else {
                return (
                    StatusCode::NOT_FOUND,
                    axum::Json(json!({
                        "code": "DEVICE_NOT_FOUND",
                        "message": "device not found; create a device first from /api/devices or provide a valid X-Device-Id",
                        "results": { "device_id": requested_device }
                    })),
                )
                    .into_response();
            };
            (device.id().to_owned(), false, true)
        }
    };

    ws.on_upgrade(move |socket| {
        serve_events(
            socket,
            state,
            target_device_id,
            events,
            strip_raw,
            allow_session,
        )
    })
}

#[derive(Deserialize)]
struct Incoming {
    #[serde(default)]
    code: String,
}

async fn serve_dashboard(mut socket: WebSocket, state: AppState) {
    let hub = state.devices.hub().clone();
    let mut rx = hub.subscribe();
    loop {
        tokio::select! {
            outgoing = rx.recv() => match outgoing {
                Ok(text) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    tracing::info!("disconnecting slow websocket client");
                    break;
                }
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    let Ok(msg) = serde_json::from_str::<Incoming>(&text) else { break };
                    if msg.code == "FETCH_DEVICES" {
                        let devices = usecase::app::device_list(&state.devices).await;
                        hub.publish("LIST_DEVICES", "Device found", devices);
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

fn event_matches(filters: &[String], event: &str, allow_session: bool) -> bool {
    let lower = event.to_ascii_lowercase();
    if !allow_session && matches!(lower.as_str(), "device.qr" | "device.passkey") {
        return false;
    }
    filters.iter().any(|f| f == "*" || f == &lower)
}

async fn serve_events(
    mut socket: WebSocket,
    state: AppState,
    device_id: String,
    filters: Vec<String>,
    strip_raw: bool,
    allow_session: bool,
) {
    let hub = state.devices.hub().clone();
    let mut rx = hub.subscribe_events();
    let mut disconnect_rx = hub.subscribe_disconnects();
    loop {
        tokio::select! {
            outgoing = rx.recv() => match outgoing {
                Ok(ev) => {
                    if ev.device_id != device_id || !event_matches(&filters, &ev.event, allow_session) {
                        continue;
                    }
                    let mut envelope = ev.envelope;
                    if strip_raw
                        && let Some(payload) = envelope.get_mut("payload").and_then(|v| v.as_object_mut())
                    {
                        payload.remove("raw");
                    }
                    let frame = json!({
                        "code": "WEBHOOK_EVENT",
                        "message": ev.event,
                        "result": envelope,
                    });
                    if let Ok(text) = serde_json::to_string(&frame)
                        && socket.send(Message::Text(text.into())).await.is_err()
                    {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    tracing::info!(device = %device_id, "disconnecting slow websocket event client");
                    break;
                }
                Err(RecvError::Closed) => break,
            },
            disc = disconnect_rx.recv() => match disc {
                Ok(id) if id == device_id => {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}
