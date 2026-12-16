//! `🏷️ Labels` (`/api/{session}/labels*`), after WAHA `labels.controller.ts`
//! and GOWS: labels and chat memberships come from the SDK's app-state label
//! projection, writes go out as app-state patches.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, put},
};
use serde_json::{Value, json};

use super::{Body, St, profile::chat_jid};
use crate::{
    usecase::send::must_login,
    wa::{
        Jid,
        sdk::{
            Client,
            wacore::types::labels::{ChatLabel, ChatLabelsSyncState, ChatLabelsView},
        },
    },
    waha::{
        error::{WahaError, WahaResult},
        ids,
        labels::{self, COLORS},
        session::Waha,
    },
};

/// WAHA allows at most this many user labels.
const MAX_LABELS: usize = 20;

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/labels", get(all).post(create))
        .route("/api/{session}/labels/{label}", put(update).delete(delete))
        .route(
            "/api/{session}/labels/chats/{chat}",
            get(chat_labels).put(put_chat_labels),
        )
        .route("/api/{session}/labels/{label}/chats", get(chats_by_label))
}

fn internal(e: impl ToString) -> WahaError {
    WahaError::internal(e)
}

/// Every stored label (custom, predefined and system lists). A projection
/// that never synced is rebuilt once from the server.
async fn view(client: &Client) -> WahaResult<ChatLabelsView> {
    let labels = client.labels();
    let view = labels.view_all().await.map_err(internal)?;
    if view.sync_state != ChatLabelsSyncState::Uninitialized {
        return Ok(view);
    }
    let guard = labels.guard().map_err(internal)?;
    guard.rebuild_if_uninitialized().await.map_err(internal)?;
    labels.view_all().await.map_err(internal)
}

fn sorted(labels: impl Iterator<Item = Value>) -> Json<Value> {
    let mut list: Vec<Value> = labels.collect();
    labels::sort(&mut list);
    Json(Value::Array(list))
}

async fn all(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let view = view(&client).await?;
    Ok(sorted(view.labels.iter().map(labels::label_json)))
}

/// `LabelBody` after validation and `toDTO`: `(name, color)`.
pub fn label_body(body: &Value) -> WahaResult<(String, i32)> {
    let mut errors = Vec::new();
    let name = match body.get("name") {
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.is_empty() {
                errors.push("name should not be empty".to_owned());
            } else if s.chars().count() > 100 {
                errors.push("name must be shorter than or equal to 100 characters".to_owned());
            }
            s.to_owned()
        }
        _ => {
            errors.extend([
                "name must be shorter than or equal to 100 characters".to_owned(),
                "name should not be empty".to_owned(),
                "name must be a string".to_owned(),
            ]);
            String::new()
        }
    };
    let color_hex = match body.get("colorHex") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_hex_color(s) => Some(s.clone()),
        Some(_) => {
            errors.push("colorHex must be a hexadecimal color".to_owned());
            None
        }
    };
    let color = match body.get("color") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_f64(),
        Some(_) => {
            errors
                .push("color must be a number conforming to the specified constraints".to_owned());
            None
        }
    };
    if !errors.is_empty() {
        return Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": errors, "error": "Bad Request"}),
        ));
    }
    let color = match (color, color_hex) {
        (Some(_), Some(_)) => {
            return Err(WahaError::unprocessable("Use either 'color' or 'colorHex'"));
        }
        (None, None) => {
            return Err(WahaError::unprocessable(
                "'color' or 'colorHex' is required",
            ));
        }
        (Some(c), None) => c as i32,
        (None, Some(hex)) => match COLORS.iter().position(|c| *c == hex) {
            Some(i) => i as i32,
            None => {
                return Err(WahaError::unprocessable(format!(
                    "Invalid 'colorHex'. Possible values: {}",
                    COLORS.join(", ")
                )));
            }
        },
    };
    Ok((name, color))
}

/// class-validator `IsHexColor`: `#` optional, 3, 4, 6 or 8 hex digits.
fn is_hex_color(s: &str) -> bool {
    let digits = s.strip_prefix('#').unwrap_or(s);
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

fn duplicate(found: &ChatLabel) -> WahaError {
    WahaError::unprocessable(format!(
        "Label with '{}' already exists, id: {}",
        found.name, found.id
    ))
}

async fn create(
    State(waha): St,
    Path(name): Path<String>,
    Body(body): Body<Value>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let (label_name, color) = label_body(&body)?;
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let view = view(&client).await?;
    if view
        .labels
        .iter()
        .filter(|l| labels::is_user_label(l))
        .count()
        >= MAX_LABELS
    {
        return Err(WahaError::unprocessable("Maximum 20 labels allowed"));
    }
    if let Some(found) = labels::find_by_name(&view.labels, &label_name) {
        return Err(duplicate(found));
    }
    let mut label = ChatLabel::custom(labels::next_id(&view.labels), label_name);
    label.color = Some(color);
    client
        .labels()
        .write_label(&label)
        .await
        .map_err(internal)?;
    Ok((StatusCode::CREATED, Json(labels::label_json(&label))))
}

async fn update(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(body): Body<Value>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let view = view(&client).await?;
    let mut label = view
        .label(&id)
        .cloned()
        .ok_or_else(|| WahaError::not_found("Label not found"))?;
    let (label_name, color) = label_body(&body)?;
    if let Some(found) = labels::find_by_name(&view.labels, &label_name)
        && found.id != label.id
    {
        return Err(duplicate(found));
    }
    label.name = label_name;
    label.color = Some(color);
    label.list_type.get_or_insert(labels::LIST_CUSTOM);
    label.is_active.get_or_insert(true);
    client
        .labels()
        .write_label(&label)
        .await
        .map_err(internal)?;
    Ok(Json(labels::label_json(&label)))
}

async fn delete(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let view = view(&client).await?;
    if view.label(&id).is_none() {
        return Err(WahaError::not_found("Label not found"));
    }
    client.labels().delete_label(&id).await.map_err(internal)?;
    Ok(Json(json!({"result": true})))
}

/// The chat and its other address (PN ↔ LID): memberships are kept under
/// whichever one the labelling device used.
async fn chat_forms(client: &Client, chat: &Jid) -> Vec<Jid> {
    let chat = chat.to_non_ad();
    let mut forms = vec![chat.clone()];
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&chat).await {
        let other = if chat.is_lid() {
            Jid::pn(&*entry.phone_number)
        } else {
            Jid::lid(&*entry.lid)
        };
        if !forms.contains(&other) {
            forms.push(other);
        }
    }
    forms
}

/// `(label id, stored chat jid)` memberships of the chat.
fn chat_memberships(view: &ChatLabelsView, forms: &[Jid]) -> Vec<(String, Jid)> {
    view.memberships
        .iter()
        .filter(|m| forms.contains(&m.chat_jid.to_non_ad()))
        .map(|m| (m.label_id.clone(), m.chat_jid.clone()))
        .collect()
}

async fn chat_labels(
    State(waha): St,
    Path((name, chat)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let jid = chat_jid(&chat)?;
    let view = view(&client).await?;
    let forms = chat_forms(&client, &jid).await;
    let mut ids: Vec<String> = chat_memberships(&view, &forms)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    ids.dedup();
    Ok(sorted(
        ids.iter()
            .filter_map(|id| view.label(id))
            .map(labels::label_json),
    ))
}

/// `PUT /labels/chats/{chatId}` `{labels: [{id}]}`: the chat ends up with
/// exactly these labels (GOWS adds the missing, removes the rest).
async fn put_chat_labels(
    State(waha): St,
    Path((name, chat)): Path<(String, String)>,
    Body(body): Body<Value>,
) -> WahaResult<Response> {
    let Some(wanted) = body.get("labels").and_then(Value::as_array) else {
        return Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": ["labels must be an array"], "error": "Bad Request"}),
        ));
    };
    let wanted: Vec<String> = wanted
        .iter()
        .filter_map(|l| match &l["id"] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let jid = chat_jid(&chat)?.to_non_ad();
    let view = view(&client).await?;
    let current = chat_memberships(&view, &chat_forms(&client, &jid).await);
    let api = client.labels();
    for id in &wanted {
        if !current.iter().any(|(have, _)| have == id) {
            api.add_chat_label(id, &jid).await.map_err(internal)?;
        }
    }
    for (id, stored) in &current {
        if !wanted.contains(id) {
            api.remove_chat_label(id, stored).await.map_err(internal)?;
        }
    }
    Ok(StatusCode::OK.into_response())
}

/// `GET /labels/{labelId}/chats` → `[{id}]`.
async fn chats_by_label(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let view = view(&client).await?;
    let chats: Vec<Value> = view
        .chats_for_label(&id)
        .map(|jid| json!({"id": ids::to_cus(&jid.to_string())}))
        .collect();
    Ok(Json(Value::Array(chats)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_validation() {
        assert_eq!(
            label_body(&json!({"name": " Lead ", "colorHex": "#64c4ff"})).unwrap(),
            ("Lead".to_owned(), 1)
        );
        assert_eq!(label_body(&json!({"name": "A", "color": 3})).unwrap().1, 3);
        let e = label_body(&json!({"name": "A"})).unwrap_err();
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(e.body["message"], "'color' or 'colorHex' is required");
        let e = label_body(&json!({"name": "A", "color": 1, "colorHex": "#ff9485"})).unwrap_err();
        assert_eq!(e.body["message"], "Use either 'color' or 'colorHex'");
        let e = label_body(&json!({"name": "A", "colorHex": "#000000"})).unwrap_err();
        assert!(
            e.body["message"]
                .as_str()
                .unwrap()
                .starts_with("Invalid 'colorHex'")
        );
        let e = label_body(&json!({"name": "", "colorHex": "zz"})).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            e.body["message"],
            json!([
                "name should not be empty",
                "colorHex must be a hexadecimal color"
            ])
        );
    }
}
