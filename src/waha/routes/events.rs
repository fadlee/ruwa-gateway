//! `📅 Events`: `POST /api/{session}/events` sends an event message (GOWS
//! `sendEvent`); RSVPs arrive as `event.response` webhooks (`waha::rsvp`).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use serde_json::{Value, json};

use super::{
    Body, St,
    chatting::{deliver, reply_context},
};
use crate::waha::{
    error::{WahaError, WahaResult},
    rsvp,
    session::Waha,
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new().route("/api/{session}/events", post(send_event))
}

async fn send_event(
    State(waha): St,
    Path(name): Path<String>,
    Body(body): Body<Value>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let chat_id = body
        .get("chatId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut errors = Vec::new();
    if chat_id.is_empty() {
        errors.push("chatId should not be empty".to_owned());
    }
    let event = match rsvp::parse_event(body.get("event")) {
        Ok(event) => Some(event),
        Err(e) => {
            errors.extend(e);
            None
        }
    };
    if !errors.is_empty() {
        return Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": errors, "error": "Bad Request"}),
        ));
    }
    let event = event.expect("validated");
    let session = waha.working(&name).await?;
    let reply_to = body.get("reply_to").and_then(Value::as_str);
    let context = reply_context(&session, &chat_id, reply_to).await;
    let message = rsvp::build(&event, context);
    let sent = deliver(&session, &chat_id, message, &format!("📅 {}", event.name)).await?;
    Ok((StatusCode::CREATED, sent))
}
