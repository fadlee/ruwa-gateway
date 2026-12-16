//! `🆔 Profile`, `✅ Presence` and `📞 Calls` (`/api/{session}/profile*`,
//! `/api/{session}/presence*`, `/api/{session}/calls/reject`), after the
//! GOWS engine.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Body, St, chatting::FileInput};
use crate::{
    usecase::{
        call::{RejectCallRequest, reject_call},
        send::must_login,
        user::{PushNameRequest, change_avatar, change_push_name},
    },
    wa::jid::parse_jid,
    waha::{
        error::{WahaError, WahaResult},
        ids,
        presence::{self, Kind},
        session::{Session, Waha},
    },
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/profile", get(get_profile))
        .route("/api/{session}/profile/name", put(set_name))
        .route("/api/{session}/profile/status", put(set_status))
        .route(
            "/api/{session}/profile/picture",
            put(set_picture).delete(delete_picture),
        )
        .route(
            "/api/{session}/presence",
            post(set_presence).get(get_presences),
        )
        .route("/api/{session}/presence/{chat_id}", get(get_presence))
        .route(
            "/api/{session}/presence/{chat_id}/subscribe",
            post(subscribe),
        )
        .route("/api/{session}/calls/reject", post(reject))
}

fn done() -> Json<Value> {
    Json(json!({"success": true}))
}

fn created() -> (StatusCode, Json<Value>) {
    (StatusCode::CREATED, Json(json!({})))
}

/// `class-validator` style 400 for missing string fields.
pub(super) fn require(fields: &[(&str, bool)]) -> WahaResult<()> {
    let missing: Vec<String> = fields
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| format!("{name} should not be empty"))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": missing, "error": "Bad Request"}),
        ))
    }
}

/// A WAHA chat id (`@c.us`, `@lid`, `@g.us`, bare number) as an SDK JID.
pub(super) fn chat_jid(chat_id: &str) -> WahaResult<crate::wa::Jid> {
    parse_jid(&ids::to_jid(chat_id)).map_err(WahaError::bad_request)
}

/// `GET /api/{session}/profile` → `MyProfile`.
async fn get_profile(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let me = session
        .me()
        .ok_or_else(|| WahaError::unprocessable("No profile found"))?;
    let id = me["id"].as_str().unwrap_or_default().to_owned();
    let picture = session.picture(&id, false).await;
    Ok(Json(json!({
        "id": me["id"],
        "name": me["pushName"],
        "picture": picture,
    })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct NameRequest {
    name: String,
}

async fn set_name(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<NameRequest>,
) -> WahaResult<Json<Value>> {
    require(&[("name", !req.name.is_empty())])?;
    let session = waha.working(&name).await?;
    change_push_name(
        &session.device,
        PushNameRequest {
            push_name: req.name,
        },
    )
    .await?;
    Ok(done())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StatusRequest {
    status: String,
}

/// `PUT /api/{session}/profile/status`: the "About" text.
async fn set_status(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<StatusRequest>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    client
        .profile()
        .set_status_text(&req.status)
        .await
        .map_err(WahaError::internal)?;
    Ok(done())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PictureRequest {
    file: Option<FileInput>,
}

async fn set_picture(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<PictureRequest>,
) -> WahaResult<Json<Value>> {
    let file = req
        .file
        .ok_or_else(|| WahaError::bad_request("file should not be empty"))?;
    let session = waha.working(&name).await?;
    let upload = file.load(crate::media::MAX_IMAGE_SIZE).await?;
    change_avatar(&session.device, Some(upload)).await?;
    Ok(done())
}

async fn delete_picture(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    client
        .profile()
        .remove_profile_picture()
        .await
        .map_err(WahaError::internal)?;
    Ok(done())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PresenceRequest {
    chat_id: Option<String>,
    presence: String,
}

/// `POST /api/{session}/presence`: online/offline for the account,
/// typing/recording/paused in a chat.
async fn set_presence(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<PresenceRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let kind = Kind::parse(&req.presence).ok_or_else(|| {
        WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({
                "statusCode": 400,
                "message": ["presence must be one of the following values: offline, online, typing, recording, paused"],
                "error": "Bad Request",
            }),
        )
    })?;
    let chat_id = req.chat_id.filter(|c| !c.is_empty());
    match (kind.is_global(), &chat_id) {
        (true, Some(_)) => {
            return Err(WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"detail": format!("'{}' presence works on the global scope and doesn't require 'chatId' field.", kind.as_str())}),
            ));
        }
        (false, None) => {
            return Err(WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"detail": format!("'{}' presence requires 'chatId' field.", kind.as_str())}),
            ));
        }
        _ => {}
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let result = match (kind, chat_id) {
        (Kind::Online, _) => client
            .presence()
            .set_available()
            .await
            .map_err(WahaError::internal),
        (Kind::Offline, _) => client
            .presence()
            .set_unavailable()
            .await
            .map_err(WahaError::internal),
        (kind, Some(chat)) => {
            let chat = chat_jid(&chat)?;
            let chatstate = client.chatstate();
            match kind {
                Kind::Typing => chatstate.send_composing(&chat).await,
                Kind::Recording => chatstate.send_recording(&chat).await,
                _ => chatstate.send_paused(&chat).await,
            }
            .map_err(WahaError::internal)
        }
        (_, None) => Ok(()),
    };
    result?;
    session.touch();
    Ok(created())
}

/// `GET /api/{session}/presence`: every chat with known presence.
async fn get_presences(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    Ok(Json(Value::Array(
        session
            .presences
            .all()
            .iter()
            .map(|(chat, entries)| presence::chat_json(chat, entries))
            .collect(),
    )))
}

async fn subscribe_chat(session: &Session, chat_id: &str) -> WahaResult<String> {
    let client = must_login(&session.device)?;
    let jid = chat_jid(chat_id)?;
    client
        .presence()
        .subscribe(jid.clone())
        .await
        .map_err(WahaError::internal)?;
    Ok(jid.to_non_ad().to_string())
}

/// `GET /api/{session}/presence/{chatId}`: subscribes, then waits a second
/// for the first update when nothing is known yet.
async fn get_presence(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let jid = subscribe_chat(&session, &chat_id).await?;
    if session.presences.get(&jid).is_none() {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let entries = session.presences.get(&jid).unwrap_or_default();
    Ok(Json(presence::chat_json(&jid, &entries)))
}

async fn subscribe(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let session = waha.working(&name).await?;
    subscribe_chat(&session, &chat_id).await?;
    Ok(created())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RejectRequest {
    from: String,
    id: String,
}

async fn reject(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<RejectRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    require(&[("from", !req.from.is_empty()), ("id", !req.id.is_empty())])?;
    let session = waha.working(&name).await?;
    reject_call(
        &session.device,
        RejectCallRequest {
            caller_jid: ids::to_jid(&req.from),
            call_id: req.id,
        },
    )
    .await?;
    Ok(created())
}
