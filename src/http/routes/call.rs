//! `/call/*` endpoints (GOWA v10.2.0 `ui/rest/call.go` + `ui/websocket/call_audio.go`).

use std::{collections::HashMap, sync::atomic::Ordering, time::Duration};

use axum::{
    Extension, Router,
    extract::{
        Query, State,
        ws::{
            CloseFrame, Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
        },
    },
    http::{
        HeaderMap, StatusCode,
        header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;

use crate::{
    error::{ApiError, ApiResult},
    http::{
        AppState,
        device_scope::Device,
        extract::{Body, Payload},
        origin::WebSocketOrigin,
        pagination, response,
    },
    usecase::{
        call::{self, RejectCallRequest},
        voip::{
            AnswerCallRequest, AudioStreamHandle, CallStatus, MediaRequest, StartCallRequest,
            pcm_le_bytes_to_i16,
        },
    },
    wa::voip::AUDIO_FRAME_BYTES,
};

pub fn router(voip_enabled: bool) -> Router<AppState> {
    let mut r = Router::new()
        .route("/call/reject", post(reject))
        .route("/call/logs", get(logs));
    if voip_enabled {
        r = r
            .route("/call/start", post(start_call))
            .route("/call/answer", post(answer_call))
            .route("/call/hangup", post(hangup_call))
            .route("/call/status", get(call_status))
            .route("/call/media", post(control_media))
            .route("/call/recording", get(recording))
            .route("/call/audio", get(call_audio));
    }
    r
}

fn no_store_json(message: &str, status: CallStatus) -> Response {
    let mut res = response::success(message, status).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().unwrap());
    res
}

async fn reject(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<RejectCallRequest>,
) -> ApiResult<Response> {
    call::reject_call(&device, req).await?;
    Ok(response::success(
        "Call rejected successfully",
        serde_json::Value::Null,
    ))
}

async fn logs(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_db_page(&q)?;
    let chat_jid = q.get("chat_jid").map(String::as_str);
    let page = call::list_call_logs(&state.call_logs, &device, chat_jid, limit, offset).await?;
    let mut res = response::success("Success get call logs", page).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(res)
}

async fn start_call(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<StartCallRequest>,
) -> ApiResult<Response> {
    let has_global_proxy = state.devices.options().proxy.is_some();
    let status = state
        .voip
        .start_call(&device, has_global_proxy, req)
        .await?;
    Ok(no_store_json("Voice call status", status))
}

async fn answer_call(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<AnswerCallRequest>,
) -> ApiResult<Response> {
    let has_global_proxy = state.devices.options().proxy.is_some();
    let status = state
        .voip
        .answer_call(&device, has_global_proxy, req)
        .await?;
    Ok(no_store_json("Voice call status", status))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct HangupRequest {
    call_id: String,
}

async fn hangup_call(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<HangupRequest>,
) -> ApiResult<Response> {
    let status = state.voip.hangup_call(&device, &req.call_id).await?;
    Ok(no_store_json("Voice call status", status))
}

async fn call_status(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let include_details = match q.get("details").map(|s| s.trim()) {
        None | Some("") | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            return Err(ApiError::validation("details: must be true or false."));
        }
    };
    let status = state.voip.call_status(&device, include_details);
    Ok(no_store_json("Voice call status", status))
}

async fn control_media(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    headers: HeaderMap,
    mut body: Payload<MediaRequest>,
) -> ApiResult<Response> {
    let token = headers
        .get("x-call-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let audio = body.file("audio").map(|f| f.bytes);
    let status = state
        .voip
        .control_media(&device, token, body.value, audio)
        .await?;
    Ok(no_store_json("Voice call status", status))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RecordingQuery {
    call_id: String,
}

async fn recording(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    headers: HeaderMap,
    Query(q): Query<RecordingQuery>,
) -> ApiResult<Response> {
    let token = headers
        .get("x-call-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let wav = state.voip.get_recording(device.id(), &q.call_id, token)?;
    Ok((
        [
            (CACHE_CONTROL, "no-store"),
            (CONTENT_TYPE, "audio/wav"),
            (CONTENT_DISPOSITION, r#"attachment; filename="call.wav""#),
        ],
        wav,
    )
        .into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AudioQuery {
    device_id: String,
    call_id: String,
}

async fn call_audio(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<AudioQuery>,
    WebSocketOrigin(origin): WebSocketOrigin,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let Ok(ws) = ws else {
        return (StatusCode::UPGRADE_REQUIRED, "Upgrade Required").into_response();
    };
    if q.device_id.trim() != device.id() || q.call_id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "Bad Request").into_response();
    }
    if let Err(forbidden) = origin {
        return forbidden;
    }
    let device_id = device.id().to_owned();
    let call_id = q.call_id.trim().to_owned();
    ws.max_message_size(AUDIO_FRAME_BYTES)
        .on_upgrade(move |socket| serve_call_audio(socket, state, device_id, call_id))
}

async fn serve_call_audio(
    mut socket: WebSocket,
    state: AppState,
    device_id: String,
    call_id: String,
) {
    // First text frame must carry the single-use audio_token within 5 seconds.
    let token = match tokio::time::timeout(Duration::from_secs(5), socket.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) if !t.is_empty() && t.len() <= 128 => t.to_string(),
        _ => return,
    };
    let stream = match state.voip.open_audio(&device_id, &call_id, &token) {
        Ok(s) => s,
        Err(_) => {
            let _ = socket
                .send(Message::Close(Some(CloseFrame {
                    code: 1008, // Policy Violation
                    reason: "Audio unavailable".into(),
                })))
                .await;
            return;
        }
    };
    pump_audio(socket, stream).await;
}

async fn pump_audio(mut socket: WebSocket, mut stream: AudioStreamHandle) {
    if socket.send(Message::Text("ready".into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            _ = stream.done.changed() => {
                if *stream.done.borrow() {
                    break;
                }
            }
            out = stream.rx_bytes.recv() => match out {
                Ok(pcm_bytes) => {
                    if socket.send(Message::Binary(pcm_bytes.into())).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            incoming = tokio::time::timeout(Duration::from_secs(30), socket.recv()) => match incoming {
                Ok(Some(Ok(Message::Binary(bytes)))) => {
                    let Some(samples) = pcm_le_bytes_to_i16(&bytes) else {
                        break;
                    };
                    if stream.recording.load(Ordering::Relaxed) {
                        let mut buf = stream.rec_samples.lock().expect("rec lock");
                        buf.extend_from_slice(&samples);
                    }
                    let _ = stream.tx_pcm.try_send(samples);
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => break,
                Ok(Some(Ok(_))) => {}
            },
        }
    }
}
