//! Browser origin guard (GOWA `config/origin.go` + `middleware/origin.go`).
//!
//! State-changing requests that carry `Origin` or `Referer` must come from a
//! trusted origin: the request's own host (either scheme), `APP_TRUSTED_ORIGINS`
//! and specific `APP_CORS_ALLOWED_ORIGINS`. A CORS wildcard is not trusted.
//! Clients that send neither header (curl, server integrations) still pass,
//! unless Fetch Metadata marks a same-site/cross-site browser request, or a
//! browser User-Agent sends a mutating GET with no metadata at all.
//! Rejected requests get `403 CROSS_SITE_REQUEST_BLOCKED`.

use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
};

use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use super::{AppState, Settings, forwarded};
use crate::error::ApiError;

pub const CODE: &str = "CROSS_SITE_REQUEST_BLOCKED";
const MESSAGE: &str = "browser request origin is not allowed";

/// Middleware for every authenticated route (runs after basic auth, like
/// GOWA's `BrowserOriginGuard` after `basicauth`).
pub async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if !state_changing(req.method(), req.uri().path(), req.uri().query())
        || request_allowed(&req, &state.settings)
    {
        return next.run(req).await;
    }
    ApiError::new(StatusCode::FORBIDDEN, CODE, MESSAGE).into_response()
}

/// Check for WebSocket upgrades (`/ws`, `/call/audio`), which GOWA runs
/// before handing the request to the upgrader. The body has no envelope
/// beyond `code` and `message`.
pub fn reject_websocket(
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    peer: Option<IpAddr>,
    settings: &Settings,
) -> Option<Response> {
    let host = forwarded::host(headers, uri, peer, &settings.trusted_proxies);
    let allowed = browser_source_allowed(
        &host,
        settings,
        get(headers, header::ORIGIN.as_str()),
        get(headers, header::REFERER.as_str()),
        get(headers, "sec-fetch-site"),
    );
    if allowed {
        return None;
    }
    Some(
        (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "code": CODE, "message": MESSAGE })),
        )
            .into_response(),
    )
}

/// Extractor for WebSocket handlers: `Err` holds the 403 to return. Run it
/// after the upgrade and device checks, like GOWA's `upgrade()`.
pub struct WebSocketOrigin(pub Result<(), Response>);

impl axum::extract::FromRequestParts<AppState> for WebSocketOrigin {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        Ok(Self(
            match reject_websocket(&parts.headers, &parts.uri, peer, &state.settings) {
                Some(r) => Err(r),
                None => Ok(()),
            },
        ))
    }
}

fn request_allowed(req: &Request, settings: &Settings) -> bool {
    let headers = req.headers();
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    let (origin, referer, fetch_site) = (
        get(headers, header::ORIGIN.as_str()),
        get(headers, header::REFERER.as_str()),
        get(headers, "sec-fetch-site"),
    );
    // Browsers send no Fetch Metadata to a plain-HTTP origin, and a page can
    // hide its referrer on a navigation or an <img>/<script> load. Such a
    // mutating GET is only trusted from a client that is not a browser.
    if matches!(*req.method(), Method::GET | Method::HEAD)
        && origin.is_empty()
        && referer.is_empty()
        && fetch_site.is_empty()
        && get(headers, header::USER_AGENT.as_str()).contains("Mozilla/")
    {
        return false;
    }
    let host = forwarded::host(headers, req.uri(), peer, &settings.trusted_proxies);
    browser_source_allowed(&host, settings, origin, referer, fetch_site)
}

fn get<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// GOWA `BrowserSourceAllowed`.
pub fn browser_source_allowed(
    host: &str,
    settings: &Settings,
    origin: &str,
    referer: &str,
    fetch_site: &str,
) -> bool {
    let origin = origin.trim();
    let referer = referer.trim();
    let fetch_site = fetch_site.trim().to_ascii_lowercase();
    if origin.is_empty() && referer.is_empty() {
        return matches!(fetch_site.as_str(), "" | "same-origin" | "none");
    }
    if !origin.is_empty() && !origin_allowed(host, settings, origin) {
        return false;
    }
    if !referer.is_empty() && !referer_allowed(host, settings, referer) {
        return false;
    }
    true
}

fn origin_allowed(host: &str, settings: &Settings, origin: &str) -> bool {
    let Some(normalized) = normalize_origin(origin) else {
        return false;
    };
    trusted_origins(host, settings)
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&normalized))
}

fn referer_allowed(host: &str, settings: &Settings, referer: &str) -> bool {
    match url::Url::parse(referer) {
        Ok(u) if !u.scheme().is_empty() && u.host_str().is_some_and(|h| !h.is_empty()) => {
            let authority = match u.port() {
                Some(p) => format!("{}:{p}", u.host_str().unwrap_or_default()),
                None => u.host_str().unwrap_or_default().to_owned(),
            };
            origin_allowed(host, settings, &format!("{}://{authority}", u.scheme()))
        }
        _ => false,
    }
}

/// GOWA `TrustedBrowserOrigins` (without the MCP OAuth / Chatwoot URLs,
/// which ruwa does not support).
pub fn trusted_origins(host: &str, settings: &Settings) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let host = host.trim();
    let candidates = [format!("https://{host}"), format!("http://{host}")];
    for raw in candidates
        .iter()
        .map(String::as_str)
        .chain(settings.trusted_origins.iter().map(String::as_str))
        .chain(settings.cors_allowed_origins.iter().map(String::as_str))
    {
        if let Some(n) = normalize_origin(raw)
            && seen.insert(n.clone())
        {
            out.push(n);
        }
    }
    out
}

/// GOWA `NormalizeOrigin`: `scheme://host[:port]` for http(s), default
/// ports dropped; other schemes (app/extension origins) are kept as written,
/// lower-cased, without a trailing slash. `None` = not a usable origin.
pub fn normalize_origin(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "*" || raw.eq_ignore_ascii_case("null") {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    // Go's url.Parse needs a non-empty authority.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.is_empty() {
        return None;
    }
    if scheme != "http" && scheme != "https" {
        return Some(raw.to_ascii_lowercase().trim_end_matches('/').to_owned());
    }
    let (host, port) = split_host_port(host_port)?;
    let host = host.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    match port {
        None | Some("") => Some(format!("{scheme}://{host}")),
        Some("80") if scheme == "http" => Some(format!("{scheme}://{host}")),
        Some("443") if scheme == "https" => Some(format!("{scheme}://{host}")),
        Some(p) => Some(format!("{scheme}://{host}:{p}")),
    }
}

/// Splits `host[:port]` / `[v6][:port]` like Go's `Hostname()`/`Port()`.
fn split_host_port(s: &str) -> Option<(&str, Option<&str>)> {
    if let Some(rest) = s.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        return match after.strip_prefix(':') {
            Some(p) => Some((h, Some(p))),
            None if after.is_empty() => Some((h, None)),
            None => None,
        };
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Some((h, Some(p))),
        _ => Some((s, None)),
    }
}

/// GOWA `stateChangingRequest`: POST/PUT/PATCH/DELETE, plus the GETs that
/// mutate (`/devices/{id}/login` and `/group/invite-link?reset=...`).
/// `path` is relative to the base path (axum strips it when nesting).
fn state_changing(method: &Method, path: &str, query: Option<&str>) -> bool {
    match *method {
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE => true,
        Method::GET | Method::HEAD => mutating_get(path, query),
        _ => false,
    }
}

fn mutating_get(path: &str, query: Option<&str>) -> bool {
    let mut p = path.to_ascii_lowercase();
    while p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    if p == "/group/invite-link" {
        return invite_link_reset(query.unwrap_or(""));
    }
    p.starts_with("/devices/") && p.ends_with("/login") && p.matches('/').count() == 3
}

/// Fails closed on any truthy `reset` value, including Fiber binder aliases
/// (`reset[]`, `[]reset`, any letter case, `on`).
fn invite_link_reset(query: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes()).any(|(k, v)| {
        let truthy = v == "on" || matches!(&*v, "1" | "t" | "T" | "true" | "TRUE" | "True");
        truthy && query_key_is_reset(&k)
    })
}

fn query_key_is_reset(key: &str) -> bool {
    normalize_query_brackets(key).is_some_and(|k| k.eq_ignore_ascii_case("reset"))
}

/// Fiber `parseParamSquareBrackets`: `[]` is dropped, `[i]` becomes `.i`,
/// unmatched brackets do not bind.
fn normalize_query_brackets(key: &str) -> Option<String> {
    if !key.contains('[') {
        return Some(key.to_owned());
    }
    let bytes = key.as_bytes();
    let mut out = String::with_capacity(key.len());
    let mut open = 0i32;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'[' => {
                open += 1;
                if i + 1 < bytes.len() && bytes[i + 1] != b']' {
                    out.push('.');
                }
            }
            b']' => {
                open -= 1;
                if open < 0 {
                    return None;
                }
            }
            _ => out.push(b as char),
        }
    }
    (open == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(trusted: &[&str], cors: &[&str]) -> Settings {
        Settings {
            account_validation: true,
            os: String::new(),
            base_path: String::new(),
            cors_allowed_origins: cors.iter().map(|s| s.to_string()).collect(),
            trusted_origins: trusted.iter().map(|s| s.to_string()).collect(),
            trusted_proxies: vec![],
            statics_require_auth: false,
            voip_enabled: false,
        }
    }

    #[test]
    fn normalizes_origins_like_gowa() {
        let n = |s| normalize_origin(s);
        assert_eq!(
            n("https://ui.example/dashboard").as_deref(),
            Some("https://ui.example")
        );
        assert_eq!(
            n("http://localhost:3000").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            n("https://ui.example:443").as_deref(),
            Some("https://ui.example")
        );
        assert_eq!(
            n("http://UI.example:80/").as_deref(),
            Some("http://ui.example")
        );
        assert_eq!(n("http://[::1]:3000").as_deref(), Some("http://[::1]:3000"));
        assert_eq!(n("null"), None);
        assert_eq!(n("*"), None);
        assert_eq!(n("file://"), None);
        assert_eq!(
            n("Capacitor://LocalHost/").as_deref(),
            Some("capacitor://localhost")
        );
    }

    #[test]
    fn source_rules() {
        let s = settings(&["https://ui.example"], &["*"]);
        let ok = |o, r, f| browser_source_allowed("gowa.example", &s, o, r, f);
        // Non-browser clients.
        assert!(ok("", "", ""));
        assert!(ok("", "", "none"));
        assert!(ok("", "", "same-origin"));
        assert!(!ok("", "", "same-site"));
        assert!(!ok("", "", "cross-site"));
        // Own host under either scheme.
        assert!(ok("http://gowa.example", "", ""));
        assert!(ok("https://gowa.example", "", ""));
        assert!(!ok("https://gowa.example:8443", "", ""));
        assert!(!ok("https://evil.gowa.example", "", ""));
        // Configured origin; the CORS wildcard trusts nothing.
        assert!(ok("https://ui.example", "", ""));
        assert!(!ok("https://evil.example", "", ""));
        // Referer is checked too.
        assert!(ok("", "https://gowa.example/", ""));
        assert!(!ok("", "https://evil.example/phish", ""));
        assert!(!ok("https://ui.example", "https://evil.example/", ""));
        assert!(!ok("", "not a url", ""));
    }

    #[test]
    fn app_origins_match_as_written() {
        let s = settings(
            &[
                "Capacitor://LocalHost/",
                "chrome-extension://abcdefgh",
                "null",
            ],
            &[],
        );
        let ok = |o| browser_source_allowed("gowa.example", &s, o, "", "");
        assert!(ok("capacitor://localhost"));
        assert!(ok("chrome-extension://abcdefgh"));
        assert!(!ok("capacitor://evil"));
        assert!(!ok("chrome-extension://zzzzzzzz"));
        assert!(!ok("null"));
    }

    #[test]
    fn specific_cors_origins_are_trusted() {
        let s = settings(&[], &["https://cors.example"]);
        assert!(browser_source_allowed(
            "gowa.example",
            &s,
            "https://cors.example",
            "",
            ""
        ));
    }

    #[test]
    fn mutating_gets() {
        let m = |p, q| state_changing(&Method::GET, p, q);
        assert!(m("/devices/sales/login", None));
        assert!(m("/devices/sales/login//", None));
        assert!(m("/DEVICES/SALES/LOGIN", None));
        assert!(state_changing(&Method::HEAD, "/devices/sales/login", None));
        assert!(!m("/devices/sales/status", None));
        assert!(!m("/devices/login", None));
        assert!(!m("/devices/a/b/login", None));
        assert!(!m("/group/invite-link", Some("group_id=1")));
        assert!(!m("/group/invite-link", Some("reset=false")));
        assert!(!m("/group/invite-link", Some("reset[0]=true")));
        for q in [
            "reset=on",
            "Reset=true",
            "reset=false&reset=true",
            "reset=true&reset=false",
            "reset=TRUE",
            "reset=t",
            "reset=1",
            "reset[]=true",
            "Reset[]=true",
            "reset%5B%5D=true",
            "[]reset=true",
            "re[]set=true",
            "r[]e[]s[]e[]t=true",
            "%5B%5Dreset=true",
        ] {
            assert!(m("/group/invite-link", Some(q)), "{q}");
            assert!(m("/group/invite-link//", Some(q)), "{q}");
        }
        assert!(state_changing(&Method::POST, "/send/message", None));
        assert!(!state_changing(&Method::OPTIONS, "/send/message", None));
    }
}
