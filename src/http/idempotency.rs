//! `Idempotency-Key` header deduplication for `/send/*` (GOWA v10).
//!
//! Caches successful JSON responses keyed by `(device_id, method, path, key)`
//! for 24 hours so retried HTTP requests do not send duplicate WhatsApp messages.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header::CONTENT_TYPE},
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::{AppState, device_scope::Device};

pub const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";
const TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_ENTRIES: usize = 10_000;
const MAX_CACHED_BODY: usize = 256 * 1024;

#[derive(Clone)]
struct Cached {
    stored_at: Instant,
    status: StatusCode,
    content_type: Option<HeaderValue>,
    body: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct IdempotencyCache {
    entries: Arc<Mutex<HashMap<String, Cached>>>,
}

impl IdempotencyCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, composite: &str) -> Option<Cached> {
        let mut map = self.entries.lock().expect("idempotency lock");
        if let Some(entry) = map.get(composite) {
            if entry.stored_at.elapsed() <= TTL {
                return Some(entry.clone());
            }
            map.remove(composite);
        }
        None
    }

    fn insert(&self, composite: String, entry: Cached) {
        let mut map = self.entries.lock().expect("idempotency lock");
        if map.len() >= MAX_ENTRIES {
            let now = Instant::now();
            map.retain(|_, v| now.duration_since(v.stored_at) <= TTL);
            if map.len() >= MAX_ENTRIES {
                map.clear();
            }
        }
        map.insert(composite, entry);
    }
}

pub async fn middleware(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if req.method() != axum::http::Method::POST {
        return next.run(req).await;
    }
    let Some(key) = req
        .headers()
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
    else {
        return next.run(req).await;
    };

    let device_id = req
        .extensions()
        .get::<Device>()
        .map(|d| d.0.id().to_owned())
        .unwrap_or_default();
    let composite = format!("{device_id}:{}:{key}", req.uri().path());

    if let Some(cached) = state.idempotency.get(&composite) {
        crate::sysmetrics::inc_idempotent_replay();
        let mut res = (cached.status, cached.body).into_response();
        if let Some(ct) = cached.content_type {
            res.headers_mut().insert(CONTENT_TYPE, ct);
        }
        return res;
    }

    let response = next.run(req).await;
    let status = response.status();
    if !status.is_success() {
        return response;
    }
    let content_type = response.headers().get(CONTENT_TYPE).cloned();
    let (parts, body) = response.into_parts();
    match to_bytes(body, MAX_CACHED_BODY).await {
        Ok(bytes) => {
            state.idempotency.insert(
                composite,
                Cached {
                    stored_at: Instant::now(),
                    status,
                    content_type,
                    body: bytes.to_vec(),
                },
            );
            Response::from_parts(parts, Body::from(bytes))
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "response too large").into_response(),
    }
}
