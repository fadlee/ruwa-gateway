//! `/devices/*` endpoints (GOWA `ui/rest/device.go`). Not behind the device
//! middleware: the slot comes from the path.

use std::collections::HashMap;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::app::qr_link;
use crate::http::{extract::Body, pagination};
use crate::{
    error::{ApiError, ApiResult},
    http::{AppState, forwarded::PublicOrigin, response},
    storage::registry::DeviceWebhook,
    usecase::{self, device as dev},
    wa::proxy::ProxyUrl,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/devices", get(list).post(add))
        .route("/devices/{device_id}", get(info).delete(remove))
        .route("/devices/{device_id}/login", get(login))
        .route("/devices/{device_id}/login/code", post(login_code))
        .route("/devices/{device_id}/logout", post(logout))
        .route("/devices/{device_id}/reconnect", post(reconnect))
        .route("/devices/{device_id}/status", get(status))
        .route(
            "/devices/{device_id}/webhook",
            get(get_webhook).patch(update_webhook),
        )
        .route("/devices/{device_id}/proxy", get(get_proxy).put(set_proxy))
        .route("/devices/{device_id}/proxy/check", post(check_proxy))
        .route(
            "/devices/{device_id}/api-key",
            post(generate_api_key).delete(revoke_api_key),
        )
        .route("/devices/{device_id}/api-key/rotate", post(rotate_api_key))
}

fn bad_request(message: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
}

async fn views(state: &AppState) -> Vec<dev::DeviceView> {
    state
        .devices
        .list()
        .await
        .iter()
        .map(|d| dev::list_view(d))
        .collect()
}

async fn list(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let mut devices = state.devices.list().await;
    devices.sort_by(|a, b| {
        a.created_at()
            .cmp(&b.created_at())
            .then_with(|| a.id().cmp(b.id()))
    });
    let with_ref = q.get("include_sender_ref").is_some_and(|v| v == "true");
    let with_scopes = q.get("include_api_key_scopes").is_some_and(|v| v == "true");
    let views: Vec<_> = devices
        .iter()
        .map(|d| dev::view_with_options(d, with_ref, with_scopes))
        .collect();
    Ok(response::success(
        "List devices",
        pagination::paginate(views, limit, offset),
    ))
}

const ALLOWED_DEVICE_SCOPES: &[&str] = &[
    "whatsapp:read",
    "whatsapp:send",
    "whatsapp:manage",
    "whatsapp:privacy",
    "whatsapp:delete",
    "whatsapp:delete_chat",
    "whatsapp:session",
];

#[derive(Debug, Deserialize)]
struct DeviceApiKeyRequest {
    scopes: Vec<String>,
}

fn invalid_scopes(message: impl Into<String>) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_DEVICE_API_SCOPES",
        message,
    )
}

fn validate_api_key_scopes(scopes: &[String]) -> ApiResult<Vec<String>> {
    if scopes.is_empty() {
        return Err(invalid_scopes("scopes: cannot be empty."));
    }
    let mut out = Vec::with_capacity(scopes.len());
    for raw in scopes {
        let s = raw.trim();
        if !ALLOWED_DEVICE_SCOPES.contains(&s) {
            return Err(invalid_scopes(format!("scopes: unsupported scope '{s}'.")));
        }
        if out.iter().any(|x: &String| x == s) {
            return Err(invalid_scopes(format!("scopes: duplicate scope '{s}'.")));
        }
        out.push(s.to_owned());
    }
    Ok(out)
}

fn new_device_api_key() -> String {
    let a = uuid::Uuid::new_v4().simple().to_string();
    let b = uuid::Uuid::new_v4().simple().to_string();
    format!("gowa_dev_{a}{b}")
}

fn require_admin(
    principal: Option<axum::Extension<crate::http::auth::AuthPrincipal>>,
) -> ApiResult<()> {
    if matches!(
        principal,
        Some(axum::Extension(
            crate::http::auth::AuthPrincipal::Device { .. }
        ))
    ) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "ACCESS_DENIED",
            "administrator credentials required",
        ));
    }
    Ok(())
}

fn require_device_api_configured(state: &AppState) -> ApiResult<()> {
    if !state.settings.statics_require_auth || state.credentials.is_empty() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "DEVICE_API_NOT_CONFIGURED",
            "Device API keys require APP_BASIC_AUTH and APP_STATICS_REQUIRE_AUTH=true",
        ));
    }
    Ok(())
}

async fn generate_api_key(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
    principal: Option<axum::Extension<crate::http::auth::AuthPrincipal>>,
    body: Result<Body<DeviceApiKeyRequest>, ApiError>,
) -> ApiResult<Response> {
    require_admin(principal)?;
    require_device_api_configured(&state)?;
    let device = state
        .devices
        .find(&device_id)
        .await
        .ok_or_else(|| ApiError::device_not_found(&device_id))?;
    if device.has_api_key() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "DEVICE_API_KEY_CONFLICT",
            "device already has an active API key; rotate or revoke it first",
        ));
    }
    let Body(req) = body.map_err(|_| invalid_scopes("Invalid request body"))?;
    let scopes = validate_api_key_scopes(&req.scopes)?;
    let key = new_device_api_key();
    let hash = crate::http::auth::hash_api_key(&key);
    device
        .set_api_key(&hash, scopes.clone())
        .await
        .map_err(ApiError::internal)?;
    state.devices.hub().disconnect_device(device.id());
    Ok(response::success(
        "Device API key updated",
        serde_json::json!({
            "device_id": device.id(),
            "api_key": key,
            "scopes": scopes,
        }),
    ))
}

async fn rotate_api_key(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
    principal: Option<axum::Extension<crate::http::auth::AuthPrincipal>>,
    bytes: axum::body::Bytes,
) -> ApiResult<Response> {
    require_admin(principal)?;
    require_device_api_configured(&state)?;
    let device = state
        .devices
        .find(&device_id)
        .await
        .ok_or_else(|| ApiError::device_not_found(&device_id))?;
    if !device.has_api_key() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "DEVICE_API_KEY_CONFLICT",
            "device has no active API key",
        ));
    }
    let scopes = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        device.api_key_scopes()
    } else {
        let req: DeviceApiKeyRequest =
            serde_json::from_slice(&bytes).map_err(|_| invalid_scopes("Invalid request body"))?;
        validate_api_key_scopes(&req.scopes)?
    };
    let key = new_device_api_key();
    let hash = crate::http::auth::hash_api_key(&key);
    device
        .set_api_key(&hash, scopes.clone())
        .await
        .map_err(ApiError::internal)?;
    state.devices.hub().disconnect_device(device.id());
    Ok(response::success(
        "Device API key updated",
        serde_json::json!({
            "device_id": device.id(),
            "api_key": key,
            "scopes": scopes,
        }),
    ))
}

async fn revoke_api_key(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
    principal: Option<axum::Extension<crate::http::auth::AuthPrincipal>>,
) -> ApiResult<Response> {
    require_admin(principal)?;
    require_device_api_configured(&state)?;
    let device = state
        .devices
        .find(&device_id)
        .await
        .ok_or_else(|| ApiError::device_not_found(&device_id))?;
    if !device.has_api_key() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "DEVICE_API_KEY_CONFLICT",
            "device has no active API key",
        ));
    }
    device.clear_api_key().await.map_err(ApiError::internal)?;
    state.devices.hub().disconnect_device(device.id());
    Ok(response::success(
        "Device API key updated",
        serde_json::json!({ "device_id": device.id() }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddRequest {
    device_id: String,
    webhook_url: String,
    webhook_secret: String,
    webhook_events: String,
    webhook_insecure_skip_verify: bool,
    webhook_headers: std::collections::BTreeMap<String, String>,
    proxy_url: String,
}

async fn add(
    State(state): State<AppState>,
    body: Result<Body<AddRequest>, ApiError>,
) -> ApiResult<Response> {
    let Body(req) = body.map_err(|_| bad_request("Invalid request body"))?;
    let proxy_raw = req.proxy_url.trim();
    if !proxy_raw.is_empty() {
        ProxyUrl::parse(proxy_raw).map_err(ApiError::validation)?;
    }
    let device = state
        .devices
        .create(&req.device_id)
        .await
        .map_err(ApiError::internal)?;

    if !proxy_raw.is_empty() {
        device.set_proxy(proxy_raw).await.map_err(|e| {
            ApiError::internal(format!(
                "device {} created but proxy could not be saved: {e}",
                device.id()
            ))
        })?;
    }

    let has_webhook = !req.webhook_url.is_empty()
        || !req.webhook_secret.is_empty()
        || !req.webhook_events.is_empty()
        || req.webhook_insecure_skip_verify
        || !req.webhook_headers.is_empty();
    if has_webhook {
        let hook = DeviceWebhook {
            webhook_url: Some(req.webhook_url.clone()),
            webhook_secret: req.webhook_secret.clone(),
            webhook_events: req.webhook_events.clone(),
            webhook_insecure_skip_verify: req.webhook_insecure_skip_verify,
            webhook_headers: req.webhook_headers.clone(),
        };
        device.set_webhook(hook).await.map_err(|e| {
            ApiError::internal(format!(
                "device {} created but webhook config could not be saved: {e}",
                device.id()
            ))
        })?;
    }

    let view = dev::view(&device);
    let mut result = json!({
        "id": view.id,
        "display_name": view.display_name,
        "jid": view.jid,
        "state": view.state,
        "created_at": view.created_at,
    });
    if has_webhook {
        result["webhook_url"] = req.webhook_url.into();
        result["webhook_secret_set"] = (!req.webhook_secret.is_empty()).into();
        result["webhook_headers_set"] = (!req.webhook_headers.is_empty()).into();
        result["webhook_events"] = req.webhook_events.into();
        result["webhook_insecure_skip_verify"] = req.webhook_insecure_skip_verify.into();
    }
    Ok(response::success("Device added", result))
}

async fn info(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let device = dev::get(&state.devices, id.trim()).await?;
    Ok(response::success("Device info", dev::view(&device)))
}

async fn remove(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    dev::validate_id(id)?;
    // Schedules are keyed by the slot id, which `id` may only alias (a JID).
    let device = state.devices.find(id).await;
    // Creating a Blast takes this lock too, so none can slip in behind the
    // cleanup and wait for a new slot with the same name.
    let _guard = match &device {
        Some(device) => Some(device.login_lock.lock().await),
        None => None,
    };
    state.devices.remove(id).await?;
    if let Some(device) = &device {
        state.scheduler.delete_device(device.id()).await;
        state.blasts.delete_device(device.id()).await;
    }
    state.devices.hub().publish(
        "DEVICE_REMOVED",
        format!("Device {id} removed"),
        json!({ "device_id": id, "devices": views(&state).await }),
    );
    Ok(response::success("Device removed", Value::Null))
}

async fn login(
    State(state): State<AppState>,
    Path(id): Path<String>,
    origin: PublicOrigin,
) -> ApiResult<Response> {
    let id = id.trim();
    let device = dev::ensure(&state.devices, id).await?;
    let qr = usecase::app::login(&state.devices, &device).await?;
    Ok(response::success(
        "Login success",
        json!({
            "device_id": id,
            "qr_link": qr_link(&origin, &state, &device, &qr.image_path).await,
            "qr_duration": qr.duration,
        }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LoginCodeBody {
    phone: String,
}

async fn login_code(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Body<LoginCodeBody>, ApiError>,
) -> ApiResult<Response> {
    let id = id.trim();
    let Body(req) = body.map_err(|_| bad_request("Invalid request body"))?;
    let device = dev::ensure(&state.devices, id).await?;
    let code = usecase::app::login_with_code(&state.devices, &device, req.phone.trim()).await?;
    Ok(response::success(
        "Login with code started",
        json!({ "device_id": id, "pair_code": code }),
    ))
}

async fn logout(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    dev::validate_id(id)?;
    let device = state
        .devices
        .find(id)
        .await
        .ok_or_else(|| ApiError::internal(format!("device {id} not found")))?;
    {
        let _guard = device.login_lock.lock().await;
        device.logout().await;
    }
    state.devices.hub().publish(
        "DEVICE_LOGGED_OUT",
        format!("Device {id} logged out (slot kept)"),
        json!({ "device_id": id, "devices": views(&state).await }),
    );
    Ok(response::success(
        "Logout requested",
        json!({ "device_id": id }),
    ))
}

async fn reconnect(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    dev::reconnect(&state.devices, id).await?;
    Ok(response::success(
        "Reconnect requested",
        json!({ "device_id": id }),
    ))
}

async fn status(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    let device = dev::get(&state.devices, id).await?;
    let (connected, logged_in) = if device.has_session() {
        (device.is_connected(), device.is_logged_in())
    } else {
        (false, false)
    };
    Ok(response::success(
        "Device status",
        json!({
            "device_id": id,
            "jid": device.jid().unwrap_or_default(),
            "is_connected": connected,
            "is_logged_in": logged_in,
            "is_business": logged_in && device.is_business(),
        }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct WebhookRequest {
    webhook_url: Option<String>,
    webhook_secret: Option<String>,
    webhook_events: Option<String>,
    webhook_insecure_skip_verify: Option<bool>,
    webhook_headers: Option<std::collections::BTreeMap<String, String>>,
}

fn validate_webhook_urls(raw: &str) -> ApiResult<()> {
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = url::Url::parse(part)
            .map_err(|_| ApiError::validation(format!("invalid webhook_url: {part}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ApiError::validation(format!(
                "webhook_url must use http or https: {part}"
            )));
        }
    }
    Ok(())
}

async fn update_webhook(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Body<WebhookRequest>, ApiError>,
) -> ApiResult<Response> {
    let id = id.trim();
    let Body(req) = body.map_err(|_| bad_request("Invalid request body"))?;
    let Some(url) = req.webhook_url else {
        return Err(bad_request("webhook_url is required"));
    };
    validate_webhook_urls(&url)?;
    let device = state
        .devices
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found("device not found"))?;
    let prev = device.webhook();
    let url_changed = prev.webhook_url.as_deref().unwrap_or_default().trim() != url.trim();
    let webhook_secret = match req.webhook_secret {
        Some(s) => s,
        None if url_changed => String::new(),
        None => prev.webhook_secret,
    };
    let webhook_headers = match req.webhook_headers {
        Some(h) => h,
        None if url_changed => Default::default(),
        None => prev.webhook_headers,
    };
    let webhook_events = req.webhook_events.unwrap_or(prev.webhook_events);
    let webhook_insecure_skip_verify = req
        .webhook_insecure_skip_verify
        .unwrap_or(prev.webhook_insecure_skip_verify);

    let hook = DeviceWebhook {
        webhook_url: Some(url.clone()),
        webhook_secret: webhook_secret.clone(),
        webhook_events: webhook_events.clone(),
        webhook_insecure_skip_verify,
        webhook_headers: webhook_headers.clone(),
    };
    device
        .set_webhook(hook)
        .await
        .map_err(|e| ApiError::internal(format!("failed to set device webhook config: {e}")))?;
    state.devices.hub().publish(
        "DEVICE_WEBHOOK_CONFIG_UPDATED",
        format!("Device {id} webhook config updated"),
        json!({ "device_id": id }),
    );
    Ok(response::success(
        "Device webhook updated",
        json!({
            "device_id": id,
            "webhook_url": url,
            "webhook_secret_set": !webhook_secret.is_empty(),
            "webhook_headers_set": !webhook_headers.is_empty(),
            "webhook_events": webhook_events,
            "webhook_insecure_skip_verify": webhook_insecure_skip_verify,
        }),
    ))
}

async fn get_webhook(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    let device = state
        .devices
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found("device not found"))?;
    let hook = device.webhook();
    Ok(response::success(
        "Device webhook retrieved",
        json!({
            "device_id": id,
            "webhook_url": hook.webhook_url.unwrap_or_default(),
            "webhook_secret_set": !hook.webhook_secret.is_empty(),
            "webhook_headers_set": !hook.webhook_headers.is_empty(),
            "webhook_events": hook.webhook_events,
            "webhook_insecure_skip_verify": hook.webhook_insecure_skip_verify,
        }),
    ))
}

fn mask_proxy(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    ProxyUrl::parse(raw)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| raw.to_owned())
}

fn effective_proxy_masked(state: &AppState, device_proxy: &str) -> String {
    if !device_proxy.trim().is_empty() {
        mask_proxy(device_proxy)
    } else if let Some(global) = &state.devices.options().proxy {
        global.url().to_string()
    } else {
        String::new()
    }
}

async fn get_proxy(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let id = id.trim();
    let device = state
        .devices
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found("device not found"))?;
    let own = device.proxy_url();
    Ok(response::success(
        "Device proxy retrieved",
        json!({
            "device_id": id,
            "proxy_url": mask_proxy(&own),
            "effective_proxy_url": effective_proxy_masked(&state, &own),
            "reconnected": false,
        }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SetProxyRequest {
    proxy_url: Option<String>,
}

async fn set_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Body<SetProxyRequest>, ApiError>,
) -> ApiResult<Response> {
    let id = id.trim();
    let Body(req) = body.map_err(|_| bad_request("Invalid request body"))?;
    let Some(raw) = req.proxy_url else {
        return Err(ApiError::validation("proxy_url is required"));
    };
    let raw = raw.trim();
    if !raw.is_empty() {
        ProxyUrl::parse(raw).map_err(ApiError::validation)?;
    }
    let device = state
        .devices
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found("device not found"))?;
    device
        .set_proxy(raw)
        .await
        .map_err(|e| ApiError::internal(format!("failed to save device proxy: {e}")))?;

    let mut reconnected = false;
    if device.is_connected() || device.is_logged_in() {
        let _guard = device.login_lock.lock().await;
        if let Err(error) = device.start(&state.devices, None).await {
            tracing::warn!(device = %id, %error, "reconnect after proxy update failed");
        } else {
            reconnected = true;
        }
    }

    Ok(response::success(
        "Device proxy updated",
        json!({
            "device_id": id,
            "proxy_url": mask_proxy(raw),
            "effective_proxy_url": effective_proxy_masked(&state, raw),
            "reconnected": reconnected,
        }),
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CheckProxyRequest {
    proxy_url: Option<String>,
}

async fn check_proxy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Body<CheckProxyRequest>, ApiError>,
) -> ApiResult<Response> {
    let id = id.trim();
    let device = state
        .devices
        .get(id)
        .await
        .ok_or_else(|| ApiError::not_found("device not found"))?;
    let override_url = body
        .ok()
        .and_then(|Body(r)| r.proxy_url)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let parsed = if let Some(ref raw) = override_url {
        Some(ProxyUrl::parse(raw).map_err(ApiError::validation)?)
    } else {
        let own = device.proxy_url();
        if !own.trim().is_empty() {
            Some(ProxyUrl::parse(&own).map_err(ApiError::validation)?)
        } else {
            state
                .devices
                .options()
                .proxy
                .as_ref()
                .map(|p| p.url().clone())
        }
    };

    let masked = parsed.as_ref().map(|p| p.to_string()).unwrap_or_default();
    let started = std::time::Instant::now();
    let check_res = tokio::task::spawn_blocking(move || -> Result<u16, String> {
        let mut builder = ureq::config::Config::builder()
            .timeout_global(Some(std::time::Duration::from_secs(10)));
        if let Some(p) = parsed {
            let proxy = ureq::Proxy::new(&p.ureq_url_public()).map_err(|e| e.to_string())?;
            builder = builder.proxy(Some(proxy));
        }
        let agent: ureq::Agent = builder.build().into();
        let resp = agent
            .get("https://web.whatsapp.com/")
            .call()
            .map_err(|e| e.to_string())?;
        Ok(resp.status().as_u16())
    })
    .await
    .map_err(ApiError::internal)?;

    let latency_ms = started.elapsed().as_millis() as i64;
    match check_res {
        Ok(status_code) => Ok(response::success(
            "Proxy reaches WhatsApp",
            json!({
                "proxy_url": masked,
                "reachable": true,
                "status_code": status_code,
                "latency_ms": latency_ms,
            }),
        )),
        Err(error) => Ok(response::success(
            "Proxy check failed",
            json!({
                "proxy_url": masked,
                "reachable": false,
                "latency_ms": latency_ms,
                "error": error,
            }),
        )),
    }
}
