//! Device API key scope enforcement (`x-device-scopes` from GOWA `openapi.yaml`)
//! and signed `/statics` URL guard when any Device API key is active (v10.10.0).

use axum::{
    extract::{MatchedPath, Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use super::{AppState, auth::AuthPrincipal, device_scope::query_param, forwarded::PublicOrigin};
use crate::{device::DeviceInstance, error::ApiError};

pub fn access_denied(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "ACCESS_DENIED", message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutePolicy {
    AdminOnly,
    DeviceScoped(&'static [&'static str]),
}

const READ: &[&str] = &["whatsapp:read"];
const SEND: &[&str] = &["whatsapp:send"];
const READ_SEND: &[&str] = &["whatsapp:read", "whatsapp:send"];
const MANAGE: &[&str] = &["whatsapp:manage"];
const PRIVACY: &[&str] = &["whatsapp:privacy"];
const DELETE: &[&str] = &["whatsapp:delete"];
const DELETE_CHAT: &[&str] = &["whatsapp:delete_chat"];
const SESSION: &[&str] = &["whatsapp:session"];

/// Maps `(method, route_template)` (without `base_path`) to its authorization
/// policy from `docs/upstream/openapi.yaml`. Unknown routes fail closed as
/// [`RoutePolicy::AdminOnly`].
pub fn route_policy(method: &Method, path: &str) -> RoutePolicy {
    use RoutePolicy::{AdminOnly, DeviceScoped};
    match (method.as_str(), path) {
        // Admin-only routes
        ("GET", "/" | "/app/info" | "/app/metrics" | "/metrics" | "/devices")
        | ("POST", "/devices")
        | ("DELETE", "/devices/{device_id}")
        | ("GET" | "PATCH", "/devices/{device_id}/webhook")
        | ("GET" | "PUT", "/devices/{device_id}/proxy")
        | ("POST", "/devices/{device_id}/proxy/check")
        | ("POST" | "DELETE", "/devices/{device_id}/api-key")
        | ("POST", "/devices/{device_id}/api-key/rotate") => AdminOnly,

        // Device-scoped `/devices/{device_id}/*` routes
        ("GET", "/devices/{device_id}" | "/devices/{device_id}/status") => DeviceScoped(READ),
        ("GET", "/devices/{device_id}/login")
        | (
            "POST",
            "/devices/{device_id}/login/code"
            | "/devices/{device_id}/logout"
            | "/devices/{device_id}/reconnect",
        ) => DeviceScoped(SESSION),

        // Call
        ("GET", "/call/logs" | "/call/status") => DeviceScoped(READ),
        ("GET", "/call/audio" | "/call/recording")
        | (
            "POST",
            "/call/start" | "/call/answer" | "/call/reject" | "/call/hangup" | "/call/media",
        ) => DeviceScoped(READ_SEND),

        // Chat & labels
        ("GET", "/chats" | "/chat/{chat_jid}/messages" | "/labels") => DeviceScoped(READ),
        (
            "POST",
            "/chat/{chat_jid}/archive"
            | "/chat/{chat_jid}/disappearing"
            | "/chat/{chat_jid}/history"
            | "/chat/{chat_jid}/label"
            | "/chat/{chat_jid}/mute"
            | "/chat/{chat_jid}/pin"
            | "/chat/{chat_jid}/read"
            | "/labels",
        )
        | ("PATCH", "/labels/{label_id}") => DeviceScoped(MANAGE),
        ("POST", "/chat/{chat_jid}/delete") => DeviceScoped(DELETE_CHAT),
        ("DELETE", "/labels/{label_id}") => DeviceScoped(DELETE),

        // Group
        (
            "GET",
            "/group/info"
            | "/group/info-from-link"
            | "/group/participants"
            | "/group/participants/export"
            | "/group/participant-requests",
        ) => DeviceScoped(READ),
        ("POST", "/group/leave" | "/group/participants/remove") => DeviceScoped(DELETE),
        ("GET", "/group/invite-link")
        | (
            "POST",
            "/group"
            | "/group/announce"
            | "/group/join-approval"
            | "/group/join-with-link"
            | "/group/locked"
            | "/group/member-add-mode"
            | "/group/name"
            | "/group/participant-requests/approve"
            | "/group/participant-requests/reject"
            | "/group/participants"
            | "/group/participants/demote"
            | "/group/participants/promote"
            | "/group/photo"
            | "/group/topic",
        ) => DeviceScoped(MANAGE),

        // Message
        ("GET", "/message/{message_id}/download") => DeviceScoped(READ),
        ("POST", "/message/{message_id}/forward") => DeviceScoped(READ_SEND),
        ("POST", "/message/{message_id}/delete" | "/message/{message_id}/revoke") => {
            DeviceScoped(DELETE)
        }
        (
            "POST",
            "/message/{message_id}/poll-vote"
            | "/message/{message_id}/reaction"
            | "/message/{message_id}/update",
        ) => DeviceScoped(SEND),
        (
            "POST",
            "/message/{message_id}/pin"
            | "/message/{message_id}/played"
            | "/message/{message_id}/read"
            | "/message/{message_id}/star"
            | "/message/{message_id}/unpin"
            | "/message/{message_id}/unstar",
        ) => DeviceScoped(MANAGE),

        // Newsletter
        (
            "GET",
            "/newsletter/directory"
            | "/newsletter/info"
            | "/newsletter/live-updates"
            | "/newsletter/message-updates"
            | "/newsletter/messages"
            | "/newsletter/messages/{server_id}/download",
        ) => DeviceScoped(READ),
        (
            "POST",
            "/newsletter/create"
            | "/newsletter/follow"
            | "/newsletter/live-updates"
            | "/newsletter/mute"
            | "/newsletter/unfollow"
            | "/newsletter/unmute",
        )
        | ("DELETE", "/newsletter/live-updates") => DeviceScoped(MANAGE),

        // Send, schedules, blasts
        (
            "GET",
            "/send/schedules"
            | "/send/schedules/{schedule_id}"
            | "/send/blasts"
            | "/send/blasts/{id}"
            | "/send/blasts/{id}/recipients",
        ) => DeviceScoped(READ),
        (
            "POST",
            "/send/schedules/{schedule_id}/cancel"
            | "/send/schedules/{schedule_id}/pause"
            | "/send/schedules/{schedule_id}/resume"
            | "/send/blasts/{id}/cancel"
            | "/send/blasts/{id}/pause"
            | "/send/blasts/{id}/resume",
        ) => DeviceScoped(MANAGE),
        ("POST", "/send/interactive-reply") => DeviceScoped(READ_SEND),
        (
            "POST",
            "/send/message"
            | "/send/interactive"
            | "/send/image"
            | "/send/file"
            | "/send/video"
            | "/send/audio"
            | "/send/contact"
            | "/send/location"
            | "/send/link"
            | "/send/sticker"
            | "/send/poll"
            | "/send/presence"
            | "/send/chat-presence"
            | "/send/blasts"
            | "/send/blasts/preview",
        ) => DeviceScoped(SEND),

        // User
        (
            "GET",
            "/user/check"
            | "/user/info"
            | "/user/lid"
            | "/user/avatar"
            | "/user/business-profile"
            | "/user/my/groups"
            | "/user/my/newsletters"
            | "/user/my/privacy"
            | "/user/my/contacts"
            | "/user/my/contacts/detailed"
            | "/user/my/blocklist",
        ) => DeviceScoped(READ),
        ("POST", "/user/my/privacy" | "/user/block" | "/user/unblock") => DeviceScoped(PRIVACY),
        (
            "POST",
            "/user/about" | "/user/avatar" | "/user/presence/subscribe" | "/user/pushname",
        )
        | ("DELETE", "/user/avatar") => DeviceScoped(MANAGE),

        // WebSocket
        ("GET", "/ws") => DeviceScoped(READ),

        // Fail closed for any unmapped route
        _ => AdminOnly,
    }
}

fn strip_base<'a>(base: &str, path: &'a str) -> &'a str {
    if !base.is_empty()
        && let Some(rest) = path.strip_prefix(base)
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return if rest.is_empty() { "/" } else { rest };
    }
    path
}

fn device_path_param(base: &str, uri_path: &str) -> Option<String> {
    let rel = strip_base(base, uri_path);
    let rest = rel.strip_prefix("/devices/")?;
    let seg = rest.split('/').next()?;
    let decoded = percent_encoding::percent_decode_str(seg)
        .decode_utf8_lossy()
        .trim()
        .to_owned();
    (!decoded.is_empty()).then_some(decoded)
}

fn has_all_scopes(granted: &[String], required: &[&str]) -> bool {
    required
        .iter()
        .all(|need| granted.iter().any(|g| g == need))
}

/// Route middleware enforcing `x-device-scopes` for Device API keys and blocking
/// Basic Auth from device-scoped `/devices/{device_id}/*` endpoints on protected slots.
pub async fn enforce(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(matched) = req.extensions().get::<MatchedPath>() else {
        return next.run(req).await;
    };
    let template = strip_base(&state.settings.base_path, matched.as_str()).to_owned();
    // Static files have their own dedicated signed-URL guard.
    if template == "/statics" || template.starts_with("/statics/") {
        return next.run(req).await;
    }

    let policy = route_policy(req.method(), &template);
    let principal = req.extensions().get::<AuthPrincipal>().cloned();

    match (principal, policy) {
        (Some(AuthPrincipal::Device { .. }), RoutePolicy::AdminOnly) => {
            return access_denied("administrator credentials required").into_response();
        }
        (
            Some(AuthPrincipal::Device {
                device_id: caller_id,
                scopes,
            }),
            RoutePolicy::DeviceScoped(required),
        ) => {
            if !has_all_scopes(&scopes, required) {
                return access_denied(format!("missing required scope: {}", required.join(", ")))
                    .into_response();
            }
            if template.starts_with("/devices/{device_id}")
                && let Some(target_id) =
                    device_path_param(&state.settings.base_path, req.uri().path())
            {
                let matches_self = target_id == caller_id
                    || state
                        .devices
                        .find(&target_id)
                        .await
                        .is_some_and(|d| d.id() == caller_id);
                if !matches_self {
                    return access_denied("API key is not authorized for this device")
                        .into_response();
                }
            }
        }
        (Some(AuthPrincipal::Admin) | None, RoutePolicy::DeviceScoped(_)) => {
            if template.starts_with("/devices/{device_id}")
                && let Some(target_id) =
                    device_path_param(&state.settings.base_path, req.uri().path())
                && state
                    .devices
                    .find(&target_id)
                    .await
                    .is_some_and(|d| d.has_api_key())
            {
                return access_denied("this device requires its Device API key").into_response();
            }
        }
        (Some(AuthPrincipal::Admin) | None, RoutePolicy::AdminOnly) => {}
    }

    next.run(req).await
}

/// Computes the HMAC-SHA256 signature for a `/statics/...` URL bound to the
/// process secret, path, device ID, current key hash, and current account JID.
pub fn sign_static_path(
    secret: &[u8; 32],
    rel_path: &str,
    device_id: &str,
    api_key_hash: &str,
    jid: &str,
) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(rel_path.as_bytes());
    mac.update(b"\n");
    mac.update(device_id.as_bytes());
    mac.update(b"\n");
    mac.update(api_key_hash.as_bytes());
    mac.update(b"\n");
    mac.update(jid.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Builds a public `/statics/...` URL, signing it with `device_id` and `sig`
/// whenever any Device API key is active on the server.
pub async fn static_url(
    origin: &PublicOrigin,
    state: &AppState,
    device: &DeviceInstance,
    rel_path: &str,
) -> String {
    let base = origin.url(&state.settings.base_path, rel_path);
    if !state.devices.has_any_api_key().await {
        return base;
    }
    let jid = device.jid().unwrap_or_default();
    let sig = sign_static_path(
        state.devices.static_secret(),
        rel_path,
        device.id(),
        &device.api_key_hash(),
        &jid,
    );
    let encoded_id =
        percent_encoding::utf8_percent_encode(device.id(), percent_encoding::NON_ALPHANUMERIC);
    format!("{base}?device_id={encoded_id}&sig={sig}")
}

/// Middleware guarding `/statics/*`: while any Device API key is active, bare
/// paths are rejected for every device and signed URLs are verified against
/// the caller's credentials and scopes.
pub async fn guard_statics(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if !state.devices.has_any_api_key().await {
        return next.run(req).await;
    }

    let Some(principal) = req.extensions().get::<AuthPrincipal>().cloned() else {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    };

    let Some(device_id) = query_param(req.uri().query(), "device_id").filter(|s| !s.is_empty())
    else {
        return access_denied("signed static URL required while a Device API key is active")
            .into_response();
    };
    let Some(sig) = query_param(req.uri().query(), "sig").filter(|s| !s.is_empty()) else {
        return access_denied("signed static URL required while a Device API key is active")
            .into_response();
    };

    let Some(device) = state.devices.get(&device_id).await else {
        return access_denied("invalid static file signature").into_response();
    };

    let raw_path = strip_base(&state.settings.base_path, req.uri().path());
    let rel_path = if raw_path.starts_with("/statics/") {
        raw_path.to_owned()
    } else {
        format!("/statics/{}", raw_path.trim_start_matches('/'))
    };

    let expected = sign_static_path(
        state.devices.static_secret(),
        &rel_path,
        device.id(),
        &device.api_key_hash(),
        &device.jid().unwrap_or_default(),
    );
    if sig.len() != expected.len() || !bool::from(sig.as_bytes().ct_eq(expected.as_bytes())) {
        return access_denied("invalid static file signature").into_response();
    }

    if device.has_api_key() {
        let required_scope = if rel_path.starts_with("/statics/qrcode/") {
            "whatsapp:session"
        } else {
            "whatsapp:read"
        };
        match principal {
            AuthPrincipal::Device {
                device_id: caller_id,
                scopes,
            } if caller_id == device.id() && scopes.iter().any(|s| s == required_scope) => {}
            _ => {
                return access_denied("API key is not authorized for this static file")
                    .into_response();
            }
        }
    } else if !matches!(principal, AuthPrincipal::Admin) {
        return access_denied("administrator credentials required for unprotected device media")
            .into_response();
    }

    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_policies_match_openapi() {
        assert_eq!(
            route_policy(&Method::GET, "/app/info"),
            RoutePolicy::AdminOnly
        );
        assert_eq!(
            route_policy(&Method::POST, "/devices/{device_id}/api-key"),
            RoutePolicy::AdminOnly
        );
        assert_eq!(
            route_policy(&Method::GET, "/devices/{device_id}/status"),
            RoutePolicy::DeviceScoped(READ)
        );
        assert_eq!(
            route_policy(&Method::GET, "/devices/{device_id}/login"),
            RoutePolicy::DeviceScoped(SESSION)
        );
        assert_eq!(
            route_policy(&Method::POST, "/send/message"),
            RoutePolicy::DeviceScoped(SEND)
        );
        assert_eq!(
            route_policy(&Method::POST, "/send/interactive-reply"),
            RoutePolicy::DeviceScoped(READ_SEND)
        );
        assert_eq!(
            route_policy(&Method::POST, "/user/my/privacy"),
            RoutePolicy::DeviceScoped(PRIVACY)
        );
        assert_eq!(
            route_policy(&Method::POST, "/chat/{chat_jid}/delete"),
            RoutePolicy::DeviceScoped(DELETE_CHAT)
        );
        assert_eq!(
            route_policy(&Method::POST, "/message/{message_id}/revoke"),
            RoutePolicy::DeviceScoped(DELETE)
        );
        assert_eq!(
            route_policy(&Method::GET, "/unknown/path"),
            RoutePolicy::AdminOnly
        );
    }
}
