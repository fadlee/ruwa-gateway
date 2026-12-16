//! WAHA HTTP routes (`docs/upstream/waha/openapi.json`).

pub mod channels;
pub mod chats;
pub mod chatting;
pub mod contacts;
pub mod events;
pub mod files;
pub mod groups;
pub mod labels;
pub mod lids;
pub mod media;
pub mod pairing;
pub mod profile;
pub mod proxy;
pub mod server;
pub mod sessions;
pub mod status;

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{FromRequest, Request, rejection::JsonRejection},
    middleware,
    response::IntoResponse,
    routing::get,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{
    auth::{Auth, require_key},
    error::WahaError,
    session::Waha,
};

pub type St = axum::extract::State<Arc<Waha>>;

/// JSON body with WAHA's 400 on malformed input.
pub struct Body<T>(pub T);

impl<S, T> FromRequest<S> for Body<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = WahaError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(Self(v)),
            Err(JsonRejection::MissingJsonContentType(_)) => Err(WahaError::bad_request(
                "Content-Type must be application/json",
            )),
            Err(e) => Err(WahaError::bad_request(e.body_text())),
        }
    }
}

/// A JSON body that may be missing (NestJS reads a bodiless POST as `{}`).
pub fn loose_json(raw: &axum::body::Bytes) -> Result<Value, WahaError> {
    if raw.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_slice(raw).map_err(|e| WahaError::bad_request(e.to_string()))
}

pub fn router(waha: Arc<Waha>, auth: Auth) -> Router {
    Router::new()
        .route("/ping", get(ping))
        .route("/health", get(health))
        .route("/api/version", get(version))
        .route("/api/server/version", get(version))
        .merge(server::routes())
        .merge(sessions::routes())
        .merge(proxy::routes())
        .merge(media::routes())
        .merge(pairing::routes())
        .merge(chatting::routes())
        .merge(profile::routes())
        .merge(contacts::routes())
        .merge(chats::routes())
        .merge(groups::routes())
        .merge(lids::routes())
        .merge(labels::routes())
        .merge(events::routes())
        .merge(status::routes())
        .merge(channels::routes())
        .merge(files::routes())
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(Arc::new(auth), require_key))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(waha)
}

async fn ping() -> Json<Value> {
    Json(json!({"message": "pong"}))
}

/// `@nestjs/terminus` shape; ruwa has no external dependencies to check.
async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "info": {}, "error": {}, "details": {}}))
}

async fn version() -> Json<Value> {
    Json(super::environment())
}

async fn not_found(req: Request) -> impl IntoResponse {
    WahaError::not_found(format!("Cannot {} {}", req.method(), req.uri().path()))
}
