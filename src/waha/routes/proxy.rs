//! `🌐 Proxy` (`/api/proxy/*`) and the session proxy endpoints
//! (`/api/sessions/{session}/proxy/*`): proxy info and probes
//! (`proxy.controller.ts`, `sessions.proxy.controller.ts`).

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use serde_json::Value;

use super::{St, loose_json as body};
use crate::waha::{
    error::{WahaError, WahaResult},
    proxy::{self, Checks, ProxyConfig, WsProbe},
    session::{Waha, saved_proxy},
};

type Created = WahaResult<(StatusCode, Json<Value>)>;

pub fn routes() -> Router<Arc<Waha>> {
    const SESSION: &str = "/api/sessions/{session}/proxy";
    Router::new()
        .route("/api/proxy/info", post(info))
        .route("/api/proxy/probe/connect", post(connect))
        .route("/api/proxy/probe/http", post(http))
        .route("/api/proxy/probe/exit-ip", post(exit_ip))
        .route("/api/proxy/probe/websocket", post(websocket))
        .route(&format!("{SESSION}/info"), post(session_info))
        .route(&format!("{SESSION}/probe/connect"), post(session_connect))
        .route(&format!("{SESSION}/probe/http"), post(session_http))
        .route(&format!("{SESSION}/probe/exit-ip"), post(session_exit_ip))
        .route(
            &format!("{SESSION}/probe/websocket"),
            post(session_websocket),
        )
}

fn created(v: Value) -> Created {
    Ok((StatusCode::CREATED, Json(v)))
}

/// The probe parameters every request carries.
enum Probe {
    Connect {
        timeout: u64,
    },
    Http {
        url: String,
        method: String,
        timeout: u64,
    },
    ExitIp {
        url: String,
        timeout: u64,
    },
    WebSocket(WsProbe),
}

impl Probe {
    fn connect(c: &mut Checks, b: &Value) -> Self {
        Self::Connect {
            timeout: timeout(c, b),
        }
    }

    fn http(c: &mut Checks, b: &Value) -> Self {
        let timeout = timeout(c, b);
        Self::Http {
            url: c.url(b, "url", &["http", "https"], proxy::DEFAULT_HTTP_URL),
            method: c.one_of(b, "method", &["GET", "HEAD"], "HEAD"),
            timeout,
        }
    }

    fn exit_ip(c: &mut Checks, b: &Value) -> Self {
        let timeout = timeout(c, b);
        Self::ExitIp {
            url: c.url(
                b,
                "url",
                &["http", "https", "ftp"],
                proxy::DEFAULT_EXIT_IP_URL,
            ),
            timeout,
        }
    }

    fn websocket(c: &mut Checks, b: &Value) -> Self {
        let timeout = timeout(c, b);
        Self::WebSocket(WsProbe {
            url: c.url(b, "url", &["ws", "wss"], proxy::DEFAULT_WS_URL),
            duration: c.int(b, "duration", 1_000, 600_000, proxy::DEFAULT_WS_DURATION),
            ping_interval: c.int(b, "pingInterval", 0, 600_000, 0),
            timeout,
        })
    }

    async fn run(self, proxy: &ProxyConfig) -> Value {
        match self {
            Self::Connect { timeout } => proxy::connect(proxy, timeout).await,
            Self::Http {
                url,
                method,
                timeout,
            } => proxy::http(proxy, &url, &method, timeout).await,
            Self::ExitIp { url, timeout } => proxy::exit_ip(proxy, &url, timeout).await,
            Self::WebSocket(p) => proxy::websocket(proxy, &p).await,
        }
    }
}

fn timeout(c: &mut Checks, b: &Value) -> u64 {
    c.int(b, "timeout", 1_000, 60_000, proxy::DEFAULT_TIMEOUT)
}

/// A request-body proxy probe: `proxy` plus the probe's fields.
async fn probe_request(raw: Bytes, parse: fn(&mut Checks, &Value) -> Probe) -> Created {
    let b = body(&raw)?;
    let mut checks = Checks::new();
    let proxy = checks.proxy(&b);
    let probe = parse(&mut checks, &b);
    checks.done()?;
    created(probe.run(&proxy).await)
}

async fn info(raw: Bytes) -> Created {
    let b = body(&raw)?;
    let mut checks = Checks::new();
    let proxy = checks.proxy(&b);
    checks.done()?;
    created(proxy::info(&proxy, "request")?)
}

async fn connect(raw: Bytes) -> Created {
    probe_request(raw, Probe::connect).await
}

async fn http(raw: Bytes) -> Created {
    probe_request(raw, Probe::http).await
}

async fn exit_ip(raw: Bytes) -> Created {
    probe_request(raw, Probe::exit_ip).await
}

async fn websocket(raw: Bytes) -> Created {
    probe_request(raw, Probe::websocket).await
}

/// The saved proxy (`session`) or the environment one; 404 without the
/// session, 422 when it uses no proxy.
async fn session_proxy(waha: &Waha, name: &str) -> WahaResult<(ProxyConfig, &'static str)> {
    let session = waha
        .get(name)
        .await
        .ok_or_else(|| WahaError::not_found("Session not found"))?;
    if let Some(saved) = saved_proxy(&session.config()) {
        return Ok((saved, "session"));
    }
    waha.settings
        .env_proxy
        .clone()
        .map(|p| (p, "environment"))
        .ok_or_else(|| WahaError::unprocessable("The session does not use a proxy"))
}

async fn session_info(State(waha): St, Path(name): Path<String>) -> Created {
    let (proxy, source) = session_proxy(&waha, &name).await?;
    created(proxy::info(&proxy, source)?)
}

async fn session_probe(
    waha: &Waha,
    name: &str,
    raw: Bytes,
    parse: fn(&mut Checks, &Value) -> Probe,
) -> Created {
    let b = body(&raw)?;
    let mut checks = Checks::new();
    let probe = parse(&mut checks, &b);
    checks.done()?;
    let (proxy, _) = session_proxy(waha, name).await?;
    created(probe.run(&proxy).await)
}

async fn session_connect(State(waha): St, Path(name): Path<String>, raw: Bytes) -> Created {
    session_probe(&waha, &name, raw, Probe::connect).await
}

async fn session_http(State(waha): St, Path(name): Path<String>, raw: Bytes) -> Created {
    session_probe(&waha, &name, raw, Probe::http).await
}

async fn session_exit_ip(State(waha): St, Path(name): Path<String>, raw: Bytes) -> Created {
    session_probe(&waha, &name, raw, Probe::exit_ip).await
}

async fn session_websocket(State(waha): St, Path(name): Path<String>, raw: Bytes) -> Created {
    session_probe(&waha, &name, raw, Probe::websocket).await
}
