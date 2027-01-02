//! Server-level `/app/*` endpoints (GOWA v10: `/app/info`, `/app/metrics`).
//! Per-device lifecycle routes live under `/devices/{device_id}/*`.

use axum::{Router, extract::State, response::Response, routing::get};
use serde_json::json;

use crate::http::{AppState, forwarded::PublicOrigin, response};

/// Routes that need no device (`InitRestAppInfo`).
pub fn unscoped() -> Router<AppState> {
    Router::new()
        .route("/app/info", get(info))
        .route("/app/metrics", get(metrics))
        .route("/metrics", get(prometheus_metrics))
}

async fn info(State(state): State<AppState>) -> Response {
    let voip_enabled = state.settings.voip_enabled;
    let voip_state = if voip_enabled {
        "available"
    } else {
        "disabled"
    };
    response::success(
        "Fetch app info success",
        json!({
            "version": format!("v{}", env!("CARGO_PKG_VERSION")),
            "os": state.settings.os,
            "base_path": state.settings.base_path,
            "statics_require_auth": state.settings.statics_require_auth,
            "max_file_size": crate::media::MAX_FILE_SIZE,
            "max_video_size": crate::media::MAX_VIDEO_SIZE,
            "max_image_size": crate::media::MAX_IMAGE_SIZE,
            "chatwoot_enabled": false,
            "chatwoot_device_auto_create": false,
            "scheduled_sends": true,
            // GOWA v10.3–v10.7 feature flags; true once ruwa has the feature.
            "blast_sends": true,
            "remove_avatar": true,
            "newsletter_management": true,
            "profile_about": true,
            "group_membership_settings": true,
            "poll_vote": true,
            "chat_mute": true,
            "delete_chat": true,
            "status_styling": true,
            "custom_link_preview": true,
            "device_proxy": true,
            "webhook_headers": true,
            "login_code_body": true,
            "labels": true,
            "ws_events": true,
            "video_note": true,
            "group_status": true,
            "voip": {
                "enabled": voip_enabled,
                "available": voip_enabled,
                "state": voip_state,
                "version": "native",
            },
            "voice_calls": voip_enabled,
            // Video needs GOWA's signed worker, which ruwa does not run.
            "video_calls": false,
            "call_media": voip_enabled,
        }),
    )
}

/// Health of the instance itself (GOWA `AppMetrics`): process/container
/// memory, disk used by media and storages, and device counts.
async fn metrics(State(state): State<AppState>) -> Response {
    let options = state.devices.options();
    let storages = options
        .root
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| "storages".into());
    let system = crate::sysmetrics::snapshot(
        vec![
            ("media".to_owned(), options.media_dir.clone()),
            ("storages".to_owned(), storages.clone()),
        ],
        &storages,
    )
    .await;

    let (mut total, mut logged_in, mut connected) = (0, 0, 0);
    for device in state.devices.list().await {
        total += 1;
        logged_in += usize::from(device.is_logged_in());
        connected += usize::from(device.is_connected());
    }

    response::success(
        "Fetch app metrics success",
        json!({
            "version": format!("v{}", env!("CARGO_PKG_VERSION")),
            // Only SQLite is supported (docs/PLAN.md Fase 5: Postgres).
            "session_store": "sqlite",
            "devices": { "total": total, "logged_in": logged_in, "connected": connected },
            "system": system,
        }),
    )
}

async fn prometheus_metrics(State(state): State<AppState>) -> Response {
    use axum::response::IntoResponse;
    let options = state.devices.options();
    let storages = options
        .root
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| "storages".into());
    let system = crate::sysmetrics::snapshot(
        vec![
            ("media".to_owned(), options.media_dir.clone()),
            ("storages".to_owned(), storages.clone()),
        ],
        &storages,
    )
    .await;
    let devices: Vec<(String, bool, bool)> = state
        .devices
        .list()
        .await
        .iter()
        .map(|d| (d.id().to_owned(), d.is_connected(), d.is_logged_in()))
        .collect();
    let body = crate::sysmetrics::prometheus_text(&devices, &system);
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

/// GOWA `fmt.Sprintf("%s://%s%s/%s", c.Scheme(), c.Host(), AppBasePath, ImagePath)`,
/// signed with `device_id` and `sig` whenever any Device API key is active.
pub(crate) async fn qr_link(
    origin: &PublicOrigin,
    state: &AppState,
    device: &crate::device::DeviceInstance,
    image_path: &str,
) -> String {
    crate::http::scopes::static_url(origin, state, device, &format!("/{image_path}")).await
}
