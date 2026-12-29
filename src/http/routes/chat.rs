//! `/chats` and `/chat/{chat_jid}/*` (GOWA `ui/rest/chat.go`).
//!
//! Unlike `/send/*`, a body that cannot be bound is a 400 `VALIDATION_ERROR`
//! `Invalid request body` here, and query values that do not parse fall
//! back to their defaults (Fiber `Query[T]`).

use std::collections::HashMap;

use axum::{
    Extension, Router,
    body::Bytes,
    extract::{Path, Query, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::Response,
    routing::{get, patch, post},
};
use serde::de::DeserializeOwned;

use crate::{
    error::{ApiError, ApiResult},
    http::{AppState, device_scope::Device, pagination, response},
    usecase::{
        chat::{self, ChatMessagesRequest, ListChatsRequest},
        chat_manage, label,
    },
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/chats", get(list_chats))
        .route("/chat/{chat_jid}/messages", get(messages))
        .route("/chat/{chat_jid}/pin", post(pin))
        .route("/chat/{chat_jid}/disappearing", post(disappearing))
        .route("/chat/{chat_jid}/archive", post(archive))
        .route("/chat/{chat_jid}/read", post(mark_read))
        .route("/chat/{chat_jid}/history", post(history))
        .route("/chat/{chat_jid}/mute", post(mute))
        .route("/chat/{chat_jid}/delete", post(delete))
        .route("/chat/{chat_jid}/label", post(label_chat))
        .route("/labels", get(list_labels).post(create_label))
        .route(
            "/labels/{label_id}",
            patch(update_label).delete(delete_label),
        )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

/// Percent-decoded `chat_jid` (GOWA `chatJIDParam`).
fn chat_jid(path: Result<Path<String>, PathRejection>) -> ApiResult<String> {
    path.map(|Path(jid)| jid).map_err(|e| {
        bad_request(format!(
            "invalid chat_jid path parameter: {}",
            e.body_text()
        ))
    })
}

/// Fiber `Bind().Body`: JSON or url-encoded form; anything else, including
/// an empty body, is refused.
fn bind<T: DeserializeOwned>(headers: &HeaderMap, body: &Bytes) -> ApiResult<T> {
    let invalid = || bad_request("Invalid request body");
    if body.is_empty() {
        return Err(invalid());
    }
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("application/x-www-form-urlencoded") {
        serde_html_form::from_bytes(body).map_err(|_| invalid())
    } else {
        serde_json::from_slice(body).map_err(|_| invalid())
    }
}

fn q_str(q: &HashMap<String, String>, key: &str) -> String {
    q.get(key).cloned().unwrap_or_default()
}

async fn list_chats(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_db_page(&q)?;
    let req = ListChatsRequest {
        limit,
        offset,
        search: q_str(&q, "search"),
        has_media: pagination::parse_opt_bool(&q, "has_media")?.unwrap_or(false),
        archived: pagination::parse_opt_bool(&q, "archived")?,
        label_id: q_str(&q, "label_id"),
        include_labels: pagination::parse_opt_bool(&q, "include_labels")?.unwrap_or(false),
    };
    let res = chat::list_chats(&device, req).await?;
    Ok(response::success("Success get chat list", res))
}

async fn messages(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_db_page(&q)?;
    let req = ChatMessagesRequest {
        chat_jid: chat_jid(path)?,
        limit,
        offset,
        start_time: q.get("start_time").filter(|v| !v.is_empty()).cloned(),
        end_time: q.get("end_time").filter(|v| !v.is_empty()).cloned(),
        media_only: pagination::parse_opt_bool(&q, "media_only")?.unwrap_or(false),
        is_from_me: pagination::parse_opt_bool(&q, "is_from_me")?,
        search: q_str(&q, "search"),
        include_labels: pagination::parse_opt_bool(&q, "include_labels")?.unwrap_or(false),
    };
    let res = chat::chat_messages(&device, req).await?;
    Ok(response::success("Success get chat messages", res))
}

async fn pin(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let req = bind(&headers, &body)?;
    let res = chat::pin(&device, &jid, req).await?;
    Ok(response::success(res.message.clone(), res))
}

async fn disappearing(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let req = bind(&headers, &body)?;
    let res = chat::set_disappearing(&device, &jid, req).await?;
    Ok(response::success(res.message.clone(), res))
}

async fn archive(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let req = bind(&headers, &body)?;
    let res = chat::archive(&device, &jid, req).await?;
    Ok(response::success(res.message.clone(), res))
}

/// GOWA `MuteChat`: JSON only; an omitted `duration_seconds` is 0, an
/// explicit `null` is refused.
async fn mute(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    if !mime.eq_ignore_ascii_case("application/json") {
        return Err(bad_request("Content-Type must be application/json"));
    }
    #[derive(serde::Deserialize)]
    struct MuteBody {
        #[serde(default)]
        muted: Option<bool>,
        #[serde(default = "zero")]
        duration_seconds: Option<i64>,
    }
    fn zero() -> Option<i64> {
        Some(0)
    }
    let body: MuteBody =
        serde_json::from_slice(&body).map_err(|_| bad_request("Invalid request body"))?;
    let Some(duration_seconds) = body.duration_seconds else {
        return Err(bad_request(
            "duration_seconds cannot be null; omit it or send 0 to mute always",
        ));
    };
    let req = chat_manage::MuteRequest {
        muted: body.muted,
        duration_seconds,
    };
    let res = chat_manage::mute(&device, &jid, req).await?;
    Ok(response::success(res.message.clone(), res))
}

/// GOWA `DeleteChat`: no body.
async fn delete(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
) -> ApiResult<Response> {
    let jid = path.map(|Path(jid)| jid).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "Invalid chat_jid",
        )
    })?;
    chat_manage::delete(&device, &jid).await?;
    Ok(response::success("Chat deleted", serde_json::Value::Null))
}

async fn mark_read(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let req = bind(&headers, &body)?;
    let res = chat::mark_read(&device, &jid, req).await?;
    Ok(response::success(res.message.clone(), res))
}

async fn history(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    // The body is optional here: an empty one uses the default count.
    let req = if body.is_empty() {
        Default::default()
    } else {
        bind(&headers, &body)?
    };
    let res = chat::request_history(&device, &jid, req).await?;
    Ok(response::success(
        "History sync requested successfully",
        res,
    ))
}

/// `GET /labels` (GOWA v10.6.0).
async fn list_labels(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let labels = label::list(&device).await?;
    Ok(response::success(
        "Success get labels",
        pagination::paginate(labels, limit, offset),
    ))
}

async fn create_label(
    Extension(Device(device)): Extension<Device>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let req = bind(&headers, &body)?;
    let res = label::create(&device, req).await?;
    Ok(response::success("Label created", res))
}

async fn update_label(
    Extension(Device(device)): Extension<Device>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let req = bind(&headers, &body)?;
    let res = label::update(&device, &id, req).await?;
    Ok(response::success("Label updated", res))
}

async fn delete_label(
    Extension(Device(device)): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    label::delete(&device, &id).await?;
    Ok(response::success("Label deleted", serde_json::Value::Null))
}

async fn label_chat(
    Extension(Device(device)): Extension<Device>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jid = chat_jid(path)?;
    let req: label::LabelChatRequest = bind(&headers, &body)?;
    let res = label::label_chat(&device, &jid, req).await?;
    let message = if res.labeled {
        "Label added to chat"
    } else {
        "Label removed from chat"
    };
    Ok(response::success(message, res))
}
