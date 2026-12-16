//! `🖥️ Sessions` (`/api/sessions/*`).

use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Body, St};
use crate::waha::{error::WahaResult, session::Waha};
use axum::extract::State;

pub fn routes() -> Router<std::sync::Arc<Waha>> {
    Router::new()
        .route("/api/sessions", get(list).post(create))
        .route("/api/sessions/start", post(deprecated_start))
        .route("/api/sessions/stop", post(deprecated_stop))
        .route("/api/sessions/logout", post(deprecated_logout))
        .route(
            "/api/sessions/{session}",
            get(info).put(update).delete(remove),
        )
        .route("/api/sessions/{session}/me", get(me))
        .route("/api/sessions/{session}/start", post(start))
        .route("/api/sessions/{session}/stop", post(stop))
        .route("/api/sessions/{session}/logout", post(logout))
        .route("/api/sessions/{session}/restart", post(restart))
        .route("/api/sessions/{session}/timelock", get(timelock))
        .route("/api/sessions/{session}/capping", get(capping))
}

/// `ReachoutTimelockData`, fetched fresh from WhatsApp (and tracked).
async fn timelock(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.get_or_404(&name).await?;
    let client = crate::usecase::send::must_login(&session.device)?;
    let state = client
        .mex()
        .fetch_reachout_timelock()
        .await
        .map_err(|e| crate::waha::error::WahaError::internal(e.to_string()))?;
    let data = crate::waha::restrictions::timelock_data(&state);
    waha.update_timelock(&session, data.clone());
    Ok(Json(data))
}

/// `MessageCappingData`, fetched fresh from WhatsApp (and tracked).
async fn capping(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.get_or_404(&name).await?;
    let client = crate::usecase::send::must_login(&session.device)?;
    let state = client
        .mex()
        .fetch_new_chat_message_capping_info()
        .await
        .map_err(|e| crate::waha::error::WahaError::internal(e.to_string()))?;
    let data = crate::waha::restrictions::capping_data(&state);
    waha.update_capping(&session, data.clone());
    Ok(Json(data))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ListQuery {
    all: Option<String>,
}

/// `?all=true` adds stopped sessions; ruwa keeps every session in memory,
/// so without it only running ones are listed, like WAHA.
async fn list(State(waha): St, Query(q): Query<ListQuery>) -> Json<Value> {
    let all = matches!(q.all.as_deref(), Some("true" | "1" | ""));
    let mut out = Vec::new();
    for session in waha.list().await {
        if all || session.device.is_running().await {
            out.push(session.info(false));
        }
    }
    Json(Value::Array(out))
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct CreateRequest {
    name: Option<String>,
    start: bool,
    config: Value,
}

impl Default for CreateRequest {
    fn default() -> Self {
        Self {
            name: None,
            start: true,
            config: Value::Null,
        }
    }
}

async fn create(State(waha): St, Body(req): Body<CreateRequest>) -> WahaResult<impl IntoResponse> {
    let session = waha.create(req.name, req.config).await?;
    if req.start {
        waha.start(&session).await?;
    }
    Ok((StatusCode::CREATED, Json(session.dto())))
}

async fn info(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.get_or_404(&name).await?;
    Ok(Json(session.info(true)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UpdateRequest {
    config: Value,
}

async fn update(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<UpdateRequest>,
) -> WahaResult<Json<Value>> {
    let session = waha.get_or_404(&name).await?;
    waha.update(&session, req.config).await?;
    Ok(Json(session.dto()))
}

/// Idempotent: a missing session is not an error.
async fn remove(State(waha): St, Path(name): Path<String>) -> WahaResult<StatusCode> {
    if let Some(session) = waha.get(&name).await {
        waha.delete(&session).await?;
    }
    Ok(StatusCode::OK)
}

async fn me(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.get_or_404(&name).await?;
    Ok(Json(session.me().unwrap_or(Value::Null)))
}

async fn start(State(waha): St, Path(name): Path<String>) -> WahaResult<impl IntoResponse> {
    let session = waha.get_or_404(&name).await?;
    waha.start(&session).await?;
    Ok((StatusCode::CREATED, Json(session.dto())))
}

async fn stop(State(waha): St, Path(name): Path<String>) -> WahaResult<impl IntoResponse> {
    let session = waha.get_or_404(&name).await?;
    waha.stop(&session).await;
    Ok((StatusCode::CREATED, Json(session.dto())))
}

async fn logout(State(waha): St, Path(name): Path<String>) -> WahaResult<impl IntoResponse> {
    let session = waha.get_or_404(&name).await?;
    waha.logout(&session).await?;
    Ok((StatusCode::CREATED, Json(session.dto())))
}

async fn restart(State(waha): St, Path(name): Path<String>) -> WahaResult<impl IntoResponse> {
    let session = waha.get_or_404(&name).await?;
    waha.restart(&session).await?;
    Ok((StatusCode::CREATED, Json(session.dto())))
}

/// Deprecated `POST /api/sessions/start` (`SessionStartDeprecatedRequest`):
/// create when missing (with `config`), then start.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DeprecatedRequest {
    name: String,
    config: Value,
    logout: bool,
}

fn deprecated_name(req: &DeprecatedRequest) -> String {
    if req.name.trim().is_empty() {
        "default".to_owned()
    } else {
        req.name.trim().to_owned()
    }
}

async fn deprecated_start(
    State(waha): St,
    Body(req): Body<DeprecatedRequest>,
) -> WahaResult<impl IntoResponse> {
    let name = deprecated_name(&req);
    let session = match waha.get(&name).await {
        Some(s) => {
            if !req.config.is_null() {
                waha.update(&s, req.config).await?;
            }
            s
        }
        None => waha.create(Some(name), req.config).await?,
    };
    waha.start(&session).await?;
    Ok((StatusCode::CREATED, Json(session.dto())))
}

async fn deprecated_stop(
    State(waha): St,
    Body(req): Body<DeprecatedRequest>,
) -> WahaResult<impl IntoResponse> {
    let name = deprecated_name(&req);
    if let Some(session) = waha.get(&name).await {
        if req.logout {
            waha.delete(&session).await?;
        } else {
            waha.stop(&session).await;
        }
    }
    Ok((StatusCode::CREATED, Json(json!({}))))
}

async fn deprecated_logout(
    State(waha): St,
    Body(req): Body<DeprecatedRequest>,
) -> WahaResult<impl IntoResponse> {
    let name = deprecated_name(&req);
    let session = waha.get_or_404(&name).await?;
    waha.delete(&session).await?;
    Ok((StatusCode::CREATED, Json(json!({}))))
}
