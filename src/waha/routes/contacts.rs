//! `👤 Contacts` (`/api/contacts/*`, `/api/{session}/contacts/*`), after the
//! GOWS engine: contacts come from the session's contact store. `about`,
//! `block` and `unblock` answer 501 in GOWS; ruwa implements them the way
//! the WEBJS engine answers.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Body, St,
    profile::{chat_jid, require},
};
use crate::{
    storage::chat::Contact,
    usecase::{
        send::must_login,
        user::{BlockRequest, block, unblock},
    },
    waha::{
        error::{WahaError, WahaResult},
        ids,
        session::{Session, Waha},
    },
};

const DEFAULT_SESSION: &str = "default";

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/contacts/all", get(all))
        .route("/api/contacts", get(one))
        .route("/api/contacts/about", get(about))
        .route("/api/contacts/profile-picture", get(profile_picture))
        .route("/api/contacts/block", post(block_contact))
        .route("/api/contacts/unblock", post(unblock_contact))
        .route(
            "/api/{session}/contacts/{id}",
            get(get_session_contact).put(upsert),
        )
}

fn session_name(raw: &Option<String>) -> &str {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SESSION)
}

fn non_blank(v: &str) -> Option<&str> {
    Some(v).filter(|v| !v.trim().is_empty())
}

/// GOWS `toWAContact`: `name` is the address-book name, `pushname` the
/// name the contact set.
pub fn contact_json(id: &str, contact: Option<&Contact>) -> Value {
    let name = contact.and_then(|c| {
        non_blank(&c.full_name)
            .or_else(|| non_blank(&c.first_name))
            .or_else(|| non_blank(&c.business_name))
    });
    let pushname = contact.and_then(|c| non_blank(&c.push_name));
    json!({"id": ids::to_cus(id), "name": name, "pushname": pushname})
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ListQuery {
    session: Option<String>,
    sort_by: Option<String>,
    sort_order: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

/// `GET /api/contacts/all`: person contacts (phone numbers and LIDs), one
/// per user, sorted by `id` (default) or `name`.
async fn all(State(waha): St, Query(q): Query<ListQuery>) -> WahaResult<Json<Value>> {
    let by_name = match q.sort_by.as_deref() {
        None | Some("" | "id") => false,
        Some("name") => true,
        Some(_) => {
            return Err(WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"statusCode": 400, "message": ["sortBy must be one of the following values: id, name"], "error": "Bad Request"}),
            ));
        }
    };
    let session = waha.working(session_name(&q.session)).await?;
    must_login(&session.device)?;
    let contacts = session
        .device
        .chats()
        .all_contacts(&session.device.storage_partition())
        .await
        .map_err(WahaError::internal)?;
    let mut rows: Vec<Value> = crate::usecase::user::person_contacts(&contacts)
        .into_iter()
        .map(|(jid, c)| contact_json(&jid, Some(c)))
        .collect();
    if by_name {
        rows.sort_by(|a, b| {
            let key = |v: &Value| v["name"].as_str().unwrap_or_default().to_lowercase();
            key(a).cmp(&key(b))
        });
    } else {
        rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    }
    if q.sort_order.as_deref() == Some("desc") {
        rows.reverse();
    }
    let rows = rows
        .into_iter()
        .skip(q.offset.unwrap_or(0))
        .take(q.limit.unwrap_or(usize::MAX))
        .collect();
    Ok(Json(Value::Array(rows)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ContactQuery {
    session: Option<String>,
    contact_id: String,
    refresh: Option<String>,
}

/// The stored contact for `contact_id`, also under its other key (PN/LID).
async fn find(session: &Session, contact_id: &str) -> WahaResult<Value> {
    let jid = chat_jid(contact_id)?.to_non_ad().to_string();
    let mut keys = vec![jid.clone()];
    if let Some(client) = session.device.client()
        && let Ok(pn) =
            crate::usecase::send::resolve_recipient(&client, &ids::to_jid(contact_id), false).await
    {
        let pn = pn.to_non_ad().to_string();
        if !keys.contains(&pn) {
            keys.push(pn);
        }
    }
    let found = session
        .device
        .chats()
        .contacts(&session.device.storage_partition(), keys.clone())
        .await
        .map_err(WahaError::internal)?;
    let contact = keys.iter().find_map(|k| found.get(k));
    Ok(contact_json(&jid, contact))
}

/// `GET /api/contacts?contactId=`: always answers, even for unknown numbers.
async fn one(State(waha): St, Query(q): Query<ContactQuery>) -> WahaResult<Json<Value>> {
    require(&[("contactId", !q.contact_id.is_empty())])?;
    let session = waha.working(session_name(&q.session)).await?;
    Ok(Json(find(&session, &q.contact_id).await?))
}

async fn get_session_contact(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    Ok(Json(find(&session, &id).await?))
}

/// `GET /api/contacts/about` → `{about}` (`null` when hidden).
async fn about(State(waha): St, Query(q): Query<ContactQuery>) -> WahaResult<Json<Value>> {
    require(&[("contactId", !q.contact_id.is_empty())])?;
    let session = waha.working(session_name(&q.session)).await?;
    let client = must_login(&session.device)?;
    let jid = chat_jid(&q.contact_id)?.to_non_ad();
    let infos = client
        .contacts()
        .get_user_info(std::slice::from_ref(&jid))
        .await
        .map_err(WahaError::internal)?;
    let about = infos
        .into_iter()
        .next()
        .and_then(|(_, info)| info.status)
        .filter(|s| !s.is_empty());
    Ok(Json(json!({"about": about})))
}

/// `GET /api/contacts/profile-picture` → `{profilePictureURL}`.
async fn profile_picture(
    State(waha): St,
    Query(q): Query<ContactQuery>,
) -> WahaResult<Json<Value>> {
    require(&[("contactId", !q.contact_id.is_empty())])?;
    let refresh = match q.refresh.as_deref() {
        None | Some("" | "false" | "0") => false,
        Some("true" | "1") => true,
        Some(_) => {
            return Err(WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"statusCode": 400, "message": ["refresh must be a boolean value"], "error": "Bad Request"}),
            ));
        }
    };
    let session = waha.working(session_name(&q.session)).await?;
    let url = session.picture(&q.contact_id, refresh).await;
    Ok(Json(json!({"profilePictureURL": url})))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ContactRequest {
    session: Option<String>,
    contact_id: String,
}

async fn set_blocked(
    waha: &Waha,
    req: ContactRequest,
    blocked: bool,
) -> WahaResult<(StatusCode, Json<Value>)> {
    require(&[("contactId", !req.contact_id.is_empty())])?;
    let session = waha.working(session_name(&req.session)).await?;
    let req = BlockRequest {
        phone: ids::to_jid(&req.contact_id),
    };
    if blocked {
        block(&session.device, req, false).await?;
    } else {
        unblock(&session.device, req, false).await?;
    }
    Ok((StatusCode::CREATED, Json(json!({}))))
}

async fn block_contact(
    State(waha): St,
    Body(req): Body<ContactRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    set_blocked(&waha, req, true).await
}

async fn unblock_contact(
    State(waha): St,
    Body(req): Body<ContactRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    set_blocked(&waha, req, false).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct UpdateBody {
    first_name: Option<String>,
    last_name: Option<String>,
}

/// `PUT /api/{session}/contacts/{chatId}`: save to the phone's address book
/// (app-state `contact` action; phone numbers only).
async fn upsert(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
    Body(body): Body<UpdateBody>,
) -> WahaResult<Json<Value>> {
    require(&[
        ("firstName", body.first_name.is_some()),
        ("lastName", body.last_name.is_some()),
    ])?;
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let first = body.first_name.unwrap_or_default();
    let last = body.last_name.unwrap_or_default();
    let full = [first.as_str(), last.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let jid = crate::usecase::send::resolve_recipient(&client, &ids::to_jid(&chat_id), false)
        .await?
        .to_non_ad();
    client
        .chat_actions()
        .save_contact(&jid, Some(full), Some(first), true)
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(json!({"success": true})))
}
