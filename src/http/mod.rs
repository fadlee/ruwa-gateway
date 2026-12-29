//! HTTP layer: router, middleware, GOWA response envelope.
//!
//! Route groups (as in GOWA `cmd/rest.go`):
//! - `/health` — root path, ignores the base path, no auth, plain `OK`
//! - `{base}/statics/*` — QR images and media, no auth
//! - `{base}/app/info` — auth, no device
//! - everything else — auth + device scope (`X-Device-Id` / `?device_id`)

pub mod auth;
pub mod device_scope;
pub mod extract;
pub mod forwarded;
pub mod idempotency;
pub mod origin;
pub mod pagination;
pub mod response;
pub mod routes;
pub mod scopes;

use std::sync::Arc;

use axum::{
    Router,
    http::{HeaderName, Method},
    middleware,
    routing::get,
};
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    services::ServeDir,
    trace::TraceLayer,
};

use crate::{config::Credential, device::DeviceManager};

#[derive(Debug, Clone)]
pub struct Settings {
    pub os: String,
    pub base_path: String,
    pub cors_allowed_origins: Vec<String>,
    /// `APP_TRUSTED_ORIGINS`: extra browser origins allowed to mutate.
    pub trusted_origins: Vec<String>,
    /// `APP_TRUSTED_PROXIES`.
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// `APP_STATICS_REQUIRE_AUTH`.
    pub statics_require_auth: bool,
    /// `WHATSAPP_VOIP_ENABLED`.
    pub voip_enabled: bool,
}

#[derive(Clone)]
pub struct AppState {
    pub credentials: Arc<Vec<Credential>>,
    pub devices: Arc<DeviceManager>,
    pub settings: Arc<Settings>,
    pub ui: crate::ui::UiAsset,
    pub scheduler: crate::usecase::schedule::ScheduleService,
    pub blasts: crate::usecase::blast::BlastService,
    pub call_logs: crate::storage::call_log::CallLogStore,
    pub idempotency: idempotency::IdempotencyCache,
    pub voip: crate::usecase::voip::VoipManager,
}

/// Builds the full router.
pub fn router(state: AppState) -> Router {
    let base = state.settings.base_path.clone();
    let statics_dir = state
        .devices
        .options()
        .qr_dir
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| "statics".into());

    let send_routes = routes::send::router().layer(middleware::from_fn_with_state(
        state.clone(),
        idempotency::middleware,
    ));

    let scoped = routes::call::router(state.settings.voip_enabled)
        .merge(routes::chat::router())
        .merge(routes::group::router())
        .merge(routes::message::router())
        .merge(routes::newsletter::router())
        .merge(send_routes)
        .merge(routes::blast::router())
        .merge(routes::user::router())
        .merge(routes::ws::router())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            device_scope::resolve,
        ));

    let statics = Router::new()
        .nest_service("/statics", ServeDir::new(statics_dir.clone()))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            scopes::guard_statics,
        ));

    let mut authed = Router::new()
        .route("/", get(dashboard))
        .merge(routes::app::unscoped())
        .merge(routes::devices::router())
        .merge(scoped)
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            scopes::enforce,
        ));
    if state.settings.statics_require_auth {
        authed = authed.merge(statics.clone());
    }
    // Basic auth first, then the browser origin guard (GOWA order).
    let authed = authed
        .layer(middleware::from_fn_with_state(state.clone(), origin::guard))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::basic_auth,
        ));

    let mut api = Router::new();
    if !state.settings.statics_require_auth {
        api = api.merge(statics);
    }
    let api = api
        .merge(authed)
        .fallback(response::not_found)
        .with_state(state.clone());

    let api = if base.is_empty() {
        api
    } else {
        Router::new().nest(&base, api)
    };

    Router::new()
        .route("/health", get(|| async { "OK" }))
        .merge(api)
        .layer(cors(&state.settings.cors_allowed_origins))
        .layer(TraceLayer::new_for_http())
}

/// gowa-ui at `{base}/` (behind basic auth, like GOWA).
async fn dashboard(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !state.ui.enabled() {
        return response::not_found().await.into_response();
    }
    (
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        state.ui.content().as_ref().clone(),
    )
        .into_response()
}

/// GOWA CORS: any origin unless `APP_CORS_ALLOWED_ORIGINS` is set.
fn cors(origins: &[String]) -> CorsLayer {
    let origin = if origins
        .iter()
        .all(|o| o.trim().is_empty() || o.trim() == "*")
    {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(origins.iter().filter_map(|o| o.trim().parse().ok()))
    };
    CorsLayer::new()
        .allow_origin(origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::HEAD,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            HeaderName::from_static("origin"),
            HeaderName::from_static("content-type"),
            HeaderName::from_static("accept"),
            HeaderName::from_static("authorization"),
            HeaderName::from_static("x-device-id"),
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-call-token"),
        ])
}
