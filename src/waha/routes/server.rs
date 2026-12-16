//! `🔍 Observability` (`/api/server/*`): uptime, environment and stop
//! (`server.controller.ts`). `/ping`, `/health` and `version` live in
//! [`super`].

use std::{
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{chats::parse_bool, loose_json};
use crate::waha::{
    error::{WahaError, WahaResult},
    session::Waha,
};

/// When the server started: wall clock (ms) and a monotonic mark.
static STARTED: LazyLock<(i64, Instant)> =
    LazyLock::new(|| (chrono::Utc::now().timestamp_millis(), Instant::now()));

/// Fix the start time; call once when the server starts.
pub fn mark_started() {
    LazyLock::force(&STARTED);
}

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/server/status", get(status))
        .route("/api/server/environment", get(environment))
        .route("/api/server/stop", post(stop))
}

/// `ServerStatusResponse`.
async fn status(State(waha): super::St) -> Json<Value> {
    let (started_ms, started) = *STARTED;
    let uptime = started.elapsed().as_millis() as i64;
    Json(json!({
        "startTimestamp": started_ms,
        "uptime": uptime,
        "worker": {"id": waha.settings.worker_id.clone().unwrap_or_default()},
    }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EnvironmentQuery {
    all: Option<String>,
}

/// Whether WAHA's environment endpoint shows `key` without `all`.
fn is_waha_key(key: &str) -> bool {
    key.starts_with("WAHA_") || key.starts_with("WHATSAPP_") || key == "DEBUG"
}

/// The environment sorted by key: only `WAHA_*`, `WHATSAPP_*` and `DEBUG`
/// unless `all`.
pub fn environment_map(vars: impl Iterator<Item = (String, String)>, all: bool) -> Value {
    let sorted: std::collections::BTreeMap<String, String> =
        vars.filter(|(k, _)| all || is_waha_key(k)).collect();
    Value::Object(
        sorted
            .into_iter()
            .map(|(k, v)| (k, v.into()))
            .collect::<Map<_, _>>(),
    )
}

async fn environment(Query(q): Query<EnvironmentQuery>) -> WahaResult<Json<Value>> {
    let all = parse_bool("all", q.all.as_deref())?.unwrap_or(false);
    Ok(Json(environment_map(std::env::vars(), all)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StopRequest {
    force: Value,
}

/// `StopResponse`: answers, then stops the process a second later
/// (`SIGTERM` for the graceful shutdown, `SIGKILL` with `force`); a
/// supervisor such as Docker starts it again.
async fn stop(raw: axum::body::Bytes) -> WahaResult<(StatusCode, Json<Value>)> {
    let req: StopRequest = serde_json::from_value(loose_json(&raw)?)
        .map_err(|e| WahaError::bad_request(e.to_string()))?;
    let force = match req.force {
        Value::Null => false,
        Value::Bool(b) => b,
        _ => {
            return Err(WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"statusCode": 400, "message": ["force must be a boolean value"], "error": "Bad Request"}),
            ));
        }
    };
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        terminate(force).await;
    });
    Ok((StatusCode::CREATED, Json(json!({"stopping": true}))))
}

#[cfg(not(test))]
async fn terminate(force: bool) {
    if force {
        tracing::info!("force stopping the server");
        kill(true);
        std::process::exit(0);
    }
    tracing::info!("gracefully stopping the server");
    kill(false);
    tokio::time::sleep(Duration::from_secs(10)).await;
    std::process::exit(0);
}

/// Tests must not stop the test runner.
#[cfg(test)]
async fn terminate(_force: bool) {}

#[cfg(all(unix, not(test)))]
fn kill(force: bool) {
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: signals our own process.
    unsafe {
        libc::kill(libc::getpid(), signal);
    }
}

/// No `SIGTERM` to send: exit at once.
#[cfg(all(not(unix), not(test)))]
fn kill(_force: bool) {
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_filters_and_sorts() {
        let vars = [
            ("WHATSAPP_HOOK_URL", "u"),
            ("PATH", "/bin"),
            ("DEBUG", "1"),
            ("WAHA_API_KEY", "k"),
            ("WAHAX", "no"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let env = environment_map(vars.clone(), false);
        assert_eq!(
            serde_json::to_string(&env).unwrap(),
            r#"{"DEBUG":"1","WAHA_API_KEY":"k","WHATSAPP_HOOK_URL":"u"}"#
        );
        let all = environment_map(vars, true);
        assert_eq!(all.as_object().unwrap().len(), 5);
        assert_eq!(all["PATH"], "/bin");
    }
}
