//! HTTP contract tests against a real `DeviceManager` with no paired
//! sessions (nothing here touches the network).

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use http_body_util::BodyExt;
use ruwa_gateway::{
    config::Credential,
    device::{DeviceManager, DeviceOptions},
    http::{AppState, Settings, router},
    storage::{
        Db,
        registry::{DeviceRecord, Registry},
    },
    webhook::{Dispatcher, WebhookConfig},
};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

struct Harness {
    app: Router,
    db: Db,
    devices: Arc<DeviceManager>,
    _dir: TempDir,
}

async fn harness_with(creds: Vec<Credential>, base: &str, slots: &[&str]) -> Harness {
    harness_paired(creds, base, slots, "").await
}

/// Every slot is paired to `jid` on disk but never connects.
async fn harness_paired(creds: Vec<Credential>, base: &str, slots: &[&str], jid: &str) -> Harness {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("storages/devices");
    let db = Db::open(&dir.path().join("ruwa.db").to_string_lossy()).unwrap();
    let registry = Registry::new(db.clone());
    for (i, slot) in slots.iter().enumerate() {
        let mut record = DeviceRecord::new(slot, slot, i as i64);
        record.jid = jid.into();
        registry.insert(record).await.unwrap();
    }
    let qr_dir = dir.path().join("statics/qrcode");
    let devices = DeviceManager::bootstrap(
        DeviceOptions {
            root,
            qr_dir: qr_dir.clone(),
            os: "Chrome".into(),
            media_dir: dir.path().join("statics/media"),
            auto_download_media: true,
            ignore_status_media: false,
            all_device_receipts: false,
            auto_reject_call: false,
            auto_mark_read: false,
            auto_reply: String::new(),
            presence: Default::default(),
            proxy: None,
            include_outgoing: false,
            include_raw: false,
            create_default: true,
            restore_paired: jid.is_empty(),
            full_history: None,
            pacing: None,
        },
        db.clone(),
        Dispatcher::new(WebhookConfig::default()).unwrap(),
        None,
    )
    .await
    .unwrap();
    std::fs::write(qr_dir.join("probe.png"), b"png").unwrap();
    let devices_ref = devices.clone();
    let state = AppState {
        scheduler: ruwa_gateway::usecase::schedule::ScheduleService::new(
            ruwa_gateway::storage::schedule::ScheduleStore::new(db.clone()),
            dir.path().join("storages/scheduled"),
        ),
        blasts: ruwa_gateway::usecase::blast::BlastService::new(
            devices.clone(),
            dir.path().join("storages/blasts"),
        ),
        call_logs: devices.call_logs().clone(),
        idempotency: ruwa_gateway::http::idempotency::IdempotencyCache::new(),
        voip: devices.voip().clone(),
        ui: ruwa_gateway::ui::UiAsset::new(ruwa_gateway::ui::UiConfig {
            enabled: true,
            auto_update: false,
            repo: "aldinokemal/gowa-ui".into(),
            asset_name: "gowa-ui.html".into(),
            update_interval: std::time::Duration::from_secs(3 * 3600),
            github_token: String::new(),
            pinned_sha256: String::new(),
            api_base: "https://api.github.com".into(),
            cache_dir: dir.path().join("storages/ui"),
        }),
        credentials: Arc::new(creds),
        devices,
        settings: Arc::new(Settings {
            os: "Chrome".into(),
            base_path: base.into(),
            cors_allowed_origins: vec![],
            trusted_origins: vec![],
            trusted_proxies: vec![],
            statics_require_auth: false,
            voip_enabled: false,
        }),
    };
    Harness {
        app: router(state),
        db,
        devices: devices_ref,
        _dir: dir,
    }
}

async fn harness_secure(creds: Vec<Credential>, slots: &[&str]) -> Harness {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("storages/devices");
    let db = Db::open(&dir.path().join("ruwa.db").to_string_lossy()).unwrap();
    let registry = Registry::new(db.clone());
    for (i, slot) in slots.iter().enumerate() {
        registry
            .insert(DeviceRecord::new(slot, slot, i as i64))
            .await
            .unwrap();
    }
    let qr_dir = dir.path().join("statics/qrcode");
    let media_dir = dir.path().join("statics/media");
    let devices = DeviceManager::bootstrap(
        DeviceOptions {
            root,
            qr_dir: qr_dir.clone(),
            os: "Chrome".into(),
            media_dir: media_dir.clone(),
            auto_download_media: true,
            ignore_status_media: false,
            all_device_receipts: false,
            auto_reject_call: false,
            auto_mark_read: false,
            auto_reply: String::new(),
            presence: Default::default(),
            proxy: None,
            include_outgoing: false,
            include_raw: false,
            create_default: true,
            restore_paired: true,
            full_history: None,
            pacing: None,
        },
        db.clone(),
        Dispatcher::new(WebhookConfig::default()).unwrap(),
        None,
    )
    .await
    .unwrap();
    std::fs::write(qr_dir.join("probe.png"), b"png").unwrap();
    std::fs::write(media_dir.join("doc.txt"), b"hello").unwrap();
    let devices_ref = devices.clone();
    let state = AppState {
        scheduler: ruwa_gateway::usecase::schedule::ScheduleService::new(
            ruwa_gateway::storage::schedule::ScheduleStore::new(db.clone()),
            dir.path().join("storages/scheduled"),
        ),
        blasts: ruwa_gateway::usecase::blast::BlastService::new(
            devices.clone(),
            dir.path().join("storages/blasts"),
        ),
        call_logs: devices.call_logs().clone(),
        idempotency: ruwa_gateway::http::idempotency::IdempotencyCache::new(),
        voip: devices.voip().clone(),
        ui: ruwa_gateway::ui::UiAsset::new(ruwa_gateway::ui::UiConfig {
            enabled: true,
            auto_update: false,
            repo: "aldinokemal/gowa-ui".into(),
            asset_name: "gowa-ui.html".into(),
            update_interval: std::time::Duration::from_secs(3 * 3600),
            github_token: String::new(),
            pinned_sha256: String::new(),
            api_base: "https://api.github.com".into(),
            cache_dir: dir.path().join("storages/ui"),
        }),
        credentials: Arc::new(creds),
        devices,
        settings: Arc::new(Settings {
            os: "Chrome".into(),
            base_path: String::new(),
            cors_allowed_origins: vec![],
            trusted_origins: vec![],
            trusted_proxies: vec![],
            statics_require_auth: true,
            voip_enabled: false,
        }),
    };
    Harness {
        app: router(state),
        db,
        devices: devices_ref,
        _dir: dir,
    }
}

async fn harness() -> Harness {
    harness_with(vec![], "", &[]).await
}

fn cred() -> Vec<Credential> {
    vec![Credential {
        user: "u".into(),
        pass: "p".into(),
    }]
}

async fn raw(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let (status, body) = raw(app, req).await;
    (
        status,
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}")),
    )
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn post_json(uri: &str, body: &str) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

fn authed(mut req: Request<Body>) -> Request<Body> {
    req.headers_mut().insert(
        "authorization",
        format!("Basic {}", STANDARD.encode("u:p")).parse().unwrap(),
    );
    req
}

#[tokio::test]
async fn health_is_plain_ok_at_root_even_with_base_path() {
    let h = harness_with(cred(), "/gowa", &[]).await;
    assert_eq!(
        raw(&h.app, get("/health")).await,
        (StatusCode::OK, "OK".into())
    );
}

#[tokio::test]
async fn unauthorized_is_plain_text_with_challenge() {
    let h = harness_with(cred(), "", &[]).await;
    let res = h.app.clone().oneshot(get("/app/info")).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        res.headers()["www-authenticate"]
            .to_str()
            .unwrap()
            .starts_with("Basic")
    );
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"Unauthorized");
}

#[tokio::test]
async fn wrong_password_is_rejected() {
    let h = harness_with(cred(), "", &[]).await;
    let req = Request::get("/app/info")
        .header("authorization", format!("Basic {}", STANDARD.encode("u:x")))
        .body(Body::empty())
        .unwrap();
    assert_eq!(raw(&h.app, req).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn app_info_with_auth() {
    let h = harness_with(cred(), "", &[]).await;
    let (status, body) = call(&h.app, authed(get("/app/info"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["code"], "SUCCESS");
    assert_eq!(body["message"], "Fetch app info success");
    assert_eq!(body["results"]["os"], "Chrome");
}

#[tokio::test]
async fn app_metrics_reports_devices_and_system() {
    let h = harness_with(cred(), "", &["a", "b"]).await;
    assert_eq!(
        raw(&h.app, get("/app/metrics")).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = call(&h.app, authed(get("/app/metrics"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["code"], "SUCCESS");
    assert_eq!(body["message"], "Fetch app metrics success");
    let r = &body["results"];
    assert_eq!(r["version"], format!("v{}", env!("CARGO_PKG_VERSION")));
    assert_eq!(r["session_store"], "sqlite");
    assert_eq!(
        r["devices"],
        serde_json::json!({ "total": 2, "logged_in": 0, "connected": 0 })
    );
    let system = &r["system"];
    assert!(system["uptime_seconds"].is_u64());
    assert!(system["go_version"].as_str().is_some_and(|v| !v.is_empty()));
    assert!(system["memory"]["goroutines"].is_u64());
    assert!(system["folders"]["media"]["bytes"].is_u64());
    assert!(system["folders"]["storages"]["files"].is_u64());
    // The volume of the storages folder is always readable on unix.
    #[cfg(unix)]
    assert!(system["filesystem"]["free_bytes"].is_u64());
}

#[tokio::test]
async fn app_metrics_honours_base_path_and_needs_no_device() {
    let h = harness_with(cred(), "/gowa", &[]).await;
    // No device exists and none is requested: still 200.
    let (status, _) = call(&h.app, authed(get("/gowa/app/metrics"))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &h.app,
        authed(
            Request::get("/gowa/app/metrics")
                .header("x-device-id", "nope")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn statics_need_no_auth_and_honour_base_path() {
    let h = harness_with(cred(), "/gowa", &[]).await;
    let (status, body) = raw(&h.app, get("/gowa/statics/qrcode/probe.png")).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "png"));
}

#[tokio::test]
async fn single_default_device_is_implicit() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/chats")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["pagination"]["limit"], 25);
    // Legacy /app/status was removed in v10.
    assert_eq!(
        call(&h.app, get("/app/status")).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn unknown_device_is_404_with_id() {
    let h = harness().await;
    let req = Request::get("/chats")
        .header("X-Device-Id", "nope")
        .body(Body::empty())
        .unwrap();
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "DEVICE_NOT_FOUND");
    assert_eq!(body["results"]["device_id"], "nope");
}

#[tokio::test]
async fn device_header_is_query_unescaped() {
    // GOWA `url.QueryUnescape`: `+` and `%20` are spaces, `%2B` is a plus.
    let h = harness().await;
    for (header, id) in [
        ("my+slot", "my slot"),
        ("my%20slot", "my slot"),
        ("a%2Bb", "a+b"),
    ] {
        let req = Request::get("/chats")
            .header("X-Device-Id", header)
            .body(Body::empty())
            .unwrap();
        let (status, body) = call(&h.app, req).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{header}");
        assert_eq!(body["results"]["device_id"], id, "{header}");
    }
}

#[tokio::test]
async fn several_devices_require_an_id() {
    let h = harness_with(vec![], "", &["a", "b"]).await;
    let (status, body) = call(&h.app, get("/chats")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "DEVICE_ID_REQUIRED");
    let (status, _body) = call(&h.app, get("/chats?device_id=b")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn devices_lists_slots() {
    let h = harness().await;
    let (_, body) = call(&h.app, get("/devices")).await;
    assert_eq!(body["message"], "List devices");
    assert_eq!(body["results"]["data"][0]["id"], "default");
    assert_eq!(body["results"]["pagination"]["total"], 1);
    assert_eq!(body["results"]["pagination"]["limit"], 0);
}

#[tokio::test]
async fn send_message_validates_before_login() {
    let h = harness().await;
    let (status, body) = call(&h.app, post_json("/send/message", "{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(
        body["message"],
        "message: cannot be blank; phone: cannot be blank."
    );
}

#[tokio::test]
async fn send_message_without_session_is_not_connected() {
    let h = harness().await;
    let (status, body) = call(
        &h.app,
        post_json("/send/message", r#"{"phone":"628123","message":"hi"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    assert_eq!(
        body["message"],
        "you are not connect to services server, please reconnect"
    );
}

#[tokio::test]
async fn send_message_accepts_form_bodies() {
    let h = harness().await;
    let req = Request::post("/send/message")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("phone=0812&message=hi"))
        .unwrap();
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("international format")
    );
}

#[tokio::test]
async fn reconnect_without_session_fails() {
    let h = harness().await;
    let (status, body) = call(&h.app, req("POST", "/devices/default/reconnect", "")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body["message"],
        "device default is not logged in (session deleted)"
    );
}

#[tokio::test]
async fn login_with_code_validates_phone() {
    let h = harness().await;
    let (status, body) = call(
        &h.app,
        req(
            "POST",
            "/devices/default/login/code",
            r#"{"phone":"08-12"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "phone_number(08-12): must be in a valid format"
    );
}

#[tokio::test]
async fn logout_keeps_slot() {
    let h = harness().await;
    let (status, body) = call(&h.app, req("POST", "/devices/default/logout", "")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Logout requested");
    assert_eq!(body["results"]["device_id"], "default");
    let (_, body) = call(&h.app, get("/devices")).await;
    assert_eq!(body["results"]["data"].as_array().unwrap().len(), 1);
}

fn req(method: &str, uri: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

#[tokio::test]
async fn devices_crud() {
    let h = harness().await;
    let (_, body) = call(&h.app, get("/devices")).await;
    assert_eq!(body["message"], "List devices");
    assert_eq!(body["results"]["data"][0]["id"], "default");
    assert_eq!(body["results"]["data"][0]["state"], "disconnected");
    assert!(
        body["results"]["data"][0].get("jid").is_none(),
        "jid is omitempty"
    );

    let (status, body) = call(&h.app, req("POST", "/devices", r#"{"device_id":"sales"}"#)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Device added");
    assert_eq!(body["results"]["id"], "sales");
    assert!(body["results"].get("webhook_url").is_none());

    let (status, body) = call(&h.app, req("POST", "/devices", r#"{"device_id":"sales"}"#)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["message"], "device sales already exists");

    let (_, body) = call(&h.app, req("POST", "/devices", "{}")).await;
    let generated = body["results"]["id"].as_str().unwrap().to_owned();
    assert_eq!(generated.len(), 36, "uuid id");

    let (_, body) = call(&h.app, get("/devices/sales")).await;
    assert_eq!(body["message"], "Device info");
    assert_eq!(body["results"]["id"], "sales");

    let (_, body) = call(&h.app, get("/devices/sales/status")).await;
    assert_eq!(
        body["results"],
        serde_json::json!({"device_id":"sales","jid":"","is_connected":false,"is_logged_in":false,"is_business":false})
    );

    // With three slots, device-scoped routes need an id.
    assert_eq!(call(&h.app, get("/chats")).await.0, StatusCode::BAD_REQUEST);

    let (status, body) = call(&h.app, req("DELETE", "/devices/sales", "")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Device removed");
    assert!(body.get("results").is_none());

    let (status, body) = call(&h.app, req("DELETE", "/devices/sales", "")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "device not found");

    let (status, body) = call(&h.app, get("/devices/sales")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["message"], "device sales not found");
}

#[tokio::test]
async fn devices_add_with_webhook_and_bad_body() {
    let h = harness().await;
    let (_, body) = call(
        &h.app,
        req(
            "POST",
            "/devices",
            r#"{"device_id":"a","webhook_url":"https://x","webhook_events":"message"}"#,
        ),
    )
    .await;
    assert_eq!(body["results"]["webhook_url"], "https://x");
    assert_eq!(body["results"]["webhook_secret_set"], false);
    assert_eq!(body["results"]["webhook_headers_set"], false);
    assert_eq!(body["results"]["webhook_insecure_skip_verify"], false);

    let (status, body) = call(&h.app, req("POST", "/devices", "{nope")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "Invalid request body");
}

#[tokio::test]
async fn device_webhook_roundtrip() {
    let h = harness().await;
    let (status, body) = call(&h.app, req("PATCH", "/devices/default/webhook", "{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "webhook_url is required");

    let (status, body) = call(
        &h.app,
        req(
            "PATCH",
            "/devices/default/webhook",
            r#"{"webhook_url":"https://h","webhook_secret":"s"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Device webhook updated");

    let (_, body) = call(&h.app, get("/devices/default/webhook")).await;
    assert_eq!(body["message"], "Device webhook retrieved");
    assert_eq!(body["results"]["webhook_url"], "https://h");
    assert_eq!(body["results"]["webhook_secret_set"], true);
    assert_eq!(body["results"]["webhook_headers_set"], false);
    assert_eq!(body["results"]["webhook_events"], "");

    let (status, _) = call(&h.app, get("/devices/missing/webhook")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn device_ids_with_path_characters_are_contained() {
    let h = harness().await;
    let (status, body) = call(
        &h.app,
        req("POST", "/devices", r#"{"device_id":"../escape"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["id"], "../escape");
    let (status, _) = call(&h.app, get("/devices/..%2Fescape")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn device_reconnect_and_logout_messages() {
    let h = harness().await;
    let (status, body) = call(&h.app, req("POST", "/devices/default/reconnect", "")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body["message"],
        "device default is not logged in (session deleted)"
    );
    let (status, body) = call(&h.app, req("POST", "/devices/default/logout", "")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Logout requested");
}

fn multipart(
    uri: &str,
    fields: &[(&str, &str)],
    file: Option<(&str, &str, &str, &[u8])>,
) -> Request<Body> {
    let boundary = "XBOUNDARYX";
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    if let Some((name, filename, ctype, bytes)) = file {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {ctype}\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Request::post(uri)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap()
}

async fn expect_validation(h: &Harness, req: Request<Body>, message: &str) {
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], message);
}

#[tokio::test]
async fn send_media_validation() {
    let h = harness().await;
    expect_validation(
        &h,
        multipart("/send/image", &[("phone", "628")], None),
        "either Image or ImageURL must be provided",
    )
    .await;
    expect_validation(
        &h,
        multipart(
            "/send/image",
            &[("phone", "628")],
            Some(("image", "a.gif", "image/gif", b"GIF89a")),
        ),
        "your image is not allowed. please use jpg/jpeg/png",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/image", r#"{"phone":"628","image_url":"nope"}"#),
        "ImageURL must be a valid URL",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/file", r#"{"phone":"628"}"#),
        "either File or FileURL must be provided",
    )
    .await;
    expect_validation(
        &h,
        multipart(
            "/send/video",
            &[("phone", "628")],
            Some(("video", "a.webm", "video/webm", b"x")),
        ),
        "your video type is not allowed. please use mp4/mkv/avi/x-msvideo",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/audio", r#"{"phone":"628"}"#),
        "either Audio or AudioURL must be provided",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/contact", r#"{"phone":"628"}"#),
        "contact_name: cannot be blank; contact_phone: cannot be blank.",
    )
    .await;
    expect_validation(&h, post_json("/send/contact", r#"{"phone":"628","contact_name":"A","contact_phone":"0812"}"#),
        "contact phone number must be in international format (should not start with 0). For Indonesian numbers, use 62xxx format instead of 08xxx").await;
    expect_validation(
        &h,
        post_json(
            "/send/location",
            r#"{"phone":"628","latitude":"200","longitude":"1"}"#,
        ),
        "latitude: must be a valid latitude.",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/link", r#"{"phone":"628","link":"x","caption":"c"}"#),
        "link: must be a valid URL.",
    )
    .await;
    expect_validation(
        &h,
        multipart(
            "/send/image",
            &[("phone", "628"), ("duration", "5")],
            Some(("image", "a.png", "image/png", b"x")),
        ),
        "duration must be one of: 0 (no expiry), 86400 (24h), 604800 (7d), 7776000 (90d)",
    )
    .await;
}

#[tokio::test]
async fn valid_media_send_needs_a_session() {
    let h = harness().await;
    let req = multipart(
        "/send/image",
        &[("phone", "628123"), ("caption", "hi")],
        Some(("image", "a.png", "image/png", b"x")),
    );
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    let (status, _) = call(
        &h.app,
        post_json(
            "/send/location",
            r#"{"phone":"628","latitude":"-6.2","longitude":"106.8"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn user_endpoints_require_login() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/user/check?phone=628123")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    let (status, body) = call(&h.app, get("/user/info")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "phone: cannot be blank.");
}

#[tokio::test]
async fn user_my_groups_requires_login() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/user/my/groups")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn user_profile_endpoints_require_login() {
    let h = harness().await;
    for path in [
        "/user/my/privacy",
        "/user/my/contacts",
        "/user/my/contacts/detailed",
    ] {
        let (status, body) = call(&h.app, get(path)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{path}");
    }
    let (status, body) = call(
        &h.app,
        post_json("/user/pushname", r#"{"push_name":"Ruwa"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    // GOWA binds the body first: a broken one is a 500, before the login check.
    let (status, body) = call(&h.app, post_json("/user/pushname", "{not json")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "INTERNAL_SERVER_ERROR");
}

#[tokio::test]
async fn presence_subscribe_validates_then_needs_login() {
    let h = harness().await;
    let (status, body) = call(&h.app, post_json("/user/presence/subscribe", "{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "phone: cannot be blank.");
    let (status, body) = call(
        &h.app,
        post_json("/user/presence/subscribe", r#"{"phone":"628123456789"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    let (status, _) = call(&h.app, post_json("/user/presence/subscribe", "{not json")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn user_about_validates_then_needs_login() {
    // GOWA v10.5.0 `ChangeAbout`: trimmed, 1–139 characters, then login.
    let h = harness().await;
    for body in [r#"{}"#, r#"{"about":"   "}"#] {
        let (status, res) = call(&h.app, post_json("/user/about", body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(res["code"], "VALIDATION_ERROR");
        assert_eq!(res["message"], "about: cannot be blank.");
    }
    let long = format!(r#"{{"about":"{}"}}"#, "é".repeat(140));
    let (status, res) = call(&h.app, post_json("/user/about", &long)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        res["message"],
        "about: the length must be between 1 and 139."
    );
    let ok = format!(r#"{{"about":" {} "}}"#, "é".repeat(139));
    let (status, res) = call(&h.app, post_json("/user/about", &ok)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(res["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn remove_avatar_needs_login() {
    // GOWA v10.6.0 `DELETE /user/avatar`, no body.
    let h = harness().await;
    let req = Request::delete("/user/avatar").body(Body::empty()).unwrap();
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn avatar_endpoints_validate_then_need_login() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/user/avatar")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "phone: cannot be blank.");
    let (status, body) = call(
        &h.app,
        get("/user/avatar?phone=628123456789&is_preview=true"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
    // Fiber's Bind().Query fails on a malformed boolean: 500.
    let (status, _) = call(&h.app, get("/user/avatar?phone=628&is_preview=yes")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);

    // POST: no file is a 500 before the login check; a file reaches the login check.
    let (status, _) = call(&h.app, multipart("/user/avatar", &[], None)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, body) = call(
        &h.app,
        multipart(
            "/user/avatar",
            &[],
            Some(("avatar", "a.png", "image/png", b"x")),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn dashboard_falls_back_when_not_downloaded() {
    let h = harness().await;
    let (status, body) = raw(&h.app, get("/")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("not available yet"));
}

mod websocket {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    use super::*;

    async fn serve(h: &Harness) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = h.app.clone();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    async fn next_json<S>(ws: &mut S) -> Value
    where
        S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
            + Unpin,
    {
        loop {
            let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
                .await
                .expect("ws message in time")
                .unwrap()
                .unwrap();
            if let Message::Text(t) = msg {
                return serde_json::from_str(&t).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn fetch_devices_and_device_events() {
        let h = harness_with(cred(), "", &[]).await;
        let addr = serve(&h).await;
        let auth = STANDARD.encode("u:p");
        let (mut ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{addr}/ws?device_id=default&authorization={auth}"
        ))
        .await
        .unwrap();

        ws.send(Message::Text(r#"{"code":"FETCH_DEVICES"}"#.into()))
            .await
            .unwrap();
        let ev = next_json(&mut ws).await;
        assert_eq!(ev["code"], "LIST_DEVICES");
        assert_eq!(ev["message"], "Device found");
        assert_eq!(ev["result"][0]["device"], "default");

        let (status, _) = call(
            &h.app,
            authed(req("POST", "/devices", r#"{"device_id":"b"}"#)),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(&h.app, authed(req("DELETE", "/devices/b", ""))).await;
        assert_eq!(status, StatusCode::OK);
        let ev = next_json(&mut ws).await;
        assert_eq!(ev["code"], "DEVICE_REMOVED");
        assert_eq!(ev["result"]["device_id"], "b");
        assert_eq!(ev["result"]["devices"].as_array().unwrap().len(), 1);

        let (status, _) = call(&h.app, authed(req("POST", "/devices/default/logout", ""))).await;
        assert_eq!(status, StatusCode::OK);
        let ev = next_json(&mut ws).await;
        assert_eq!(ev["code"], "DEVICE_LOGGED_OUT");
        assert_eq!(ev["message"], "Device default logged out (slot kept)");
    }

    #[tokio::test]
    async fn streams_filtered_events_and_enforces_device_api_key() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let h = harness_secure(cred(), &["a", "b"]).await;
        let addr = serve(&h).await;
        let auth = STANDARD.encode("u:p");

        // 1. Basic Auth subscriber receives only matching device & events.
        let (mut ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{addr}/ws?device_id=a&events=message,chat.archive&authorization={auth}"
        ))
        .await
        .unwrap();

        let make_env = |device_id: &str, event: &str, with_raw: bool| {
            let mut payload = serde_json::Map::new();
            payload.insert("body".into(), "hi".into());
            if with_raw {
                payload.insert("raw".into(), serde_json::json!({"secret": true}));
            }
            let mut env = serde_json::Map::new();
            env.insert("event".into(), event.into());
            env.insert("device_id".into(), device_id.into());
            env.insert("payload".into(), Value::Object(payload));
            env
        };

        // Other device + unsubscribed event are ignored.
        h.devices
            .hub()
            .publish_event("b", "message", make_env("b", "message", false));
        h.devices
            .hub()
            .publish_event("a", "message.ack", make_env("a", "message.ack", false));
        h.devices
            .hub()
            .publish_event("a", "chat.archive", make_env("a", "chat.archive", false));

        let ev = next_json(&mut ws).await;
        assert_eq!(ev["code"], "WEBHOOK_EVENT");
        assert_eq!(ev["message"], "chat.archive");
        assert_eq!(ev["result"]["device_id"], "a");

        // 2. Issuing a Device API key disconnects existing sockets for device `a`.
        let (status, issued) = call(
            &h.app,
            authed(req(
                "POST",
                "/devices/a/api-key",
                r#"{"scopes":["whatsapp:read"]}"#,
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let key = issued["results"]["api_key"].as_str().unwrap().to_owned();

        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
            .await
            .expect("disconnect on key issue");
        assert!(matches!(closed, None | Some(Ok(Message::Close(_)))));

        // 3. Connect with Device API key via Sec-WebSocket-Protocol (`gowa.device, <key>`).
        let mut ws_req = format!("ws://{addr}/ws?events=*")
            .into_client_request()
            .unwrap();
        ws_req.headers_mut().insert(
            "sec-websocket-protocol",
            format!("gowa.device, {key}").parse().unwrap(),
        );
        let (mut dev_ws, resp) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
        assert_eq!(
            resp.headers()
                .get("sec-websocket-protocol")
                .and_then(|v| v.to_str().ok()),
            Some("gowa.device")
        );

        // `device.qr` is suppressed without `whatsapp:session`; `message` arrives without `payload.raw`.
        h.devices
            .hub()
            .publish_event("a", "device.qr", make_env("a", "device.qr", false));
        h.devices
            .hub()
            .publish_event("a", "message", make_env("a", "message", true));

        let ev = next_json(&mut dev_ws).await;
        assert_eq!(ev["code"], "WEBHOOK_EVENT");
        assert_eq!(ev["message"], "message");
        assert!(ev["result"]["payload"].get("raw").is_none());

        // 4. Rotating the key disconnects the Device API socket.
        let (status, _) = call(&h.app, authed(req("POST", "/devices/a/api-key/rotate", ""))).await;
        assert_eq!(status, StatusCode::OK);
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), dev_ws.next())
            .await
            .expect("disconnect on rotate");
        assert!(matches!(closed, None | Some(Ok(Message::Close(_)))));
    }

    #[tokio::test]
    async fn untrusted_browser_origin_is_refused_before_upgrade() {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};
        let h = harness_with(cred(), "", &[]).await;
        let addr = serve(&h).await;
        let auth = STANDARD.encode("u:p");
        let url = format!("ws://{addr}/ws?device_id=default&authorization={auth}");

        let mut evil = url.clone().into_client_request().unwrap();
        evil.headers_mut()
            .insert("origin", HeaderValue::from_static("https://evil.example"));
        match tokio_tungstenite::connect_async(evil).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(res)) => {
                assert_eq!(res.status(), 403);
                let body: Value = serde_json::from_slice(res.body().as_deref().unwrap()).unwrap();
                assert_eq!(
                    body,
                    serde_json::json!({
                        "code": "CROSS_SITE_REQUEST_BLOCKED",
                        "message": "browser request origin is not allowed"
                    })
                );
            }
            other => panic!("expected 403, got {:?}", other.map(|_| ())),
        }

        let mut own = url.into_client_request().unwrap();
        own.headers_mut().insert(
            "origin",
            HeaderValue::from_str(&format!("http://{addr}")).unwrap(),
        );
        assert!(tokio_tungstenite::connect_async(own).await.is_ok());
    }

    #[tokio::test]
    async fn requires_auth_and_upgrade() {
        let h = harness_with(cred(), "", &[]).await;
        let addr = serve(&h).await;
        assert!(
            tokio_tungstenite::connect_async(format!("ws://{addr}/ws?device_id=default"))
                .await
                .is_err()
        );
        let auth = STANDARD.encode("u:p");
        let (status, _) = raw(
            &h.app,
            get(&format!("/ws?device_id=default&authorization={auth}")),
        )
        .await;
        assert_eq!(status, StatusCode::UPGRADE_REQUIRED);
    }
}

// ---- /chats, /chat/{jid}/* ----

async fn seed_chats(h: &Harness) {
    use ruwa_gateway::storage::chat::{Chat, ChatStore, ContactName, Message, Reaction};
    let s = ChatStore::new(h.db.clone());
    // Unpaired slot `default` → partition "default".
    let dev = "default";
    let chat = |jid: &str, name: &str, last: i64, archived: bool| Chat {
        jid: jid.into(),
        device_id: dev.into(),
        name: name.into(),
        last_message_time: last,
        ephemeral_expiration: if archived { 86400 } else { 0 },
        archived,
        ..Default::default()
    };
    s.store_chat(chat(
        "628222@s.whatsapp.net",
        "628222",
        1_700_000_200,
        false,
    ))
    .await
    .unwrap();
    s.store_chat(chat("1203@g.us", "", 1_700_000_100, true))
        .await
        .unwrap();
    s.store_chat(chat("628333@s.whatsapp.net", "Carol", 0, false))
        .await
        .unwrap();
    s.set_contact_name(
        dev,
        "628222@s.whatsapp.net",
        ContactName::Saved {
            first: "Bob".into(),
            full: "Bob Smith".into(),
        },
    )
    .await
    .unwrap();
    let msg = |id: &str, ts: i64, from_me: bool, content: &str| Message {
        id: id.into(),
        chat_jid: "628222@s.whatsapp.net".into(),
        device_id: dev.into(),
        sender: if from_me {
            "628111@s.whatsapp.net".into()
        } else {
            "628222@s.whatsapp.net".into()
        },
        content: content.into(),
        timestamp: ts,
        is_from_me: from_me,
        ..Default::default()
    };
    let mut reply = msg("M2", 1_700_000_200, true, "reply");
    reply.context_metadata = r#"{"replied_to_id":"M1"}"#.into();
    let mut image = msg("M3", 1_700_000_150, false, "");
    image.media_type = "image".into();
    image.filename = "image_x.jpg".into();
    image.file_length = 10;
    s.store_messages(vec![msg("M1", 1_700_000_000, false, "hello"), reply, image])
        .await
        .unwrap();
    s.store_reaction(Reaction {
        message_id: "M1".into(),
        chat_jid: "628222@s.whatsapp.net".into(),
        device_id: dev.into(),
        reactor_jid: "628222@s.whatsapp.net".into(),
        emoji: "👍".into(),
        reaction_timestamp: 1_700_000_050,
        ..Default::default()
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn chats_list_contract() {
    let h = harness().await;
    seed_chats(&h).await;
    let (status, body) = call(&h.app, get("/chats")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["code"], "SUCCESS");
    assert_eq!(body["message"], "Success get chat list");
    let r = &body["results"];
    assert_eq!(
        r["pagination"],
        serde_json::json!({"limit": 25, "offset": 0, "total": 3})
    );
    let data = r["data"].as_array().unwrap();
    assert_eq!(data.len(), 3);
    // Newest first; JID-like stored name replaced by the saved contact name.
    assert_eq!(data[0]["jid"], "628222@s.whatsapp.net");
    assert_eq!(data[0]["name"], "Bob Smith");
    assert_eq!(data[0]["last_message_time"], "2023-11-14T22:16:40Z");
    assert_eq!(data[1]["name"], "Group 1203");
    assert_eq!(data[1]["archived"], true);
    assert_eq!(data[1]["ephemeral_expiration"], 86400);
    assert_eq!(data[2]["last_message_time"], "0001-01-01T00:00:00Z");
    let keys: Vec<_> = data[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "archived",
            "created_at",
            "ephemeral_expiration",
            "jid",
            "last_message_time",
            "name",
            "updated_at"
        ]
    );

    // v10 rejects malformed limit with 400; valid archived=true returns 1.
    let (status, _) = call(&h.app, get("/chats?archived=true&limit=abc")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, body) = call(&h.app, get("/chats?archived=true")).await;
    assert_eq!(body["results"]["pagination"]["total"], 1);
    assert_eq!(body["results"]["pagination"]["limit"], 25);
    let (_, body) = call(&h.app, get("/chats?search=Car&offset=0")).await;
    assert_eq!(body["results"]["data"][0]["name"], "Carol");
    let (_, body) = call(&h.app, get("/chats?has_media=true")).await;
    assert_eq!(body["results"]["pagination"]["total"], 1);

    let (status, body) = call(&h.app, get("/chats?limit=101&offset=-1")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "limit must be between 1 and 100");
}

#[tokio::test]
async fn chat_messages_contract() {
    let h = harness().await;
    seed_chats(&h).await;
    let (status, body) = call(&h.app, get("/chat/628222%40s.whatsapp.net/messages")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Success get chat messages");
    let r = &body["results"];
    assert_eq!(
        r["pagination"],
        serde_json::json!({"limit": 25, "offset": 0, "total": 3})
    );
    assert_eq!(r["chat_info"]["name"], "Bob Smith");
    let data = r["data"].as_array().unwrap();
    assert_eq!(
        data.iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["M2", "M3", "M1"]
    );
    assert_eq!(data[0]["context_metadata"], r#"{"replied_to_id":"M1"}"#);
    assert_eq!(data[0]["sender_display_name"], "628111");
    assert!(data[0].get("reactions").is_none());
    assert!(data[0].get("call_metadata").is_none());
    assert_eq!(data[1]["media_type"], "image");
    assert_eq!(data[1]["file_length"], 10);
    assert_eq!(data[2]["sender_display_name"], "Bob Smith");
    assert_eq!(data[2]["timestamp"], "2023-11-14T22:13:20Z");
    assert_eq!(
        data[2]["reactions"],
        serde_json::json!([{
            "emoji": "👍",
            "sender_jid": "628222@s.whatsapp.net",
            "sender_display_name": "Bob Smith",
            "is_from_me": false,
            "timestamp": "2023-11-14T22:14:10Z"
        }])
    );

    // Filters; total still counts the whole chat.
    let (_, body) = call(
        &h.app,
        get("/chat/628222@s.whatsapp.net/messages?is_from_me=false&media_only=true"),
    )
    .await;
    assert_eq!(body["results"]["data"].as_array().unwrap().len(), 1);
    assert_eq!(body["results"]["pagination"]["total"], 3);
    let (_, body) = call(
        &h.app,
        get(
            "/chat/628222@s.whatsapp.net/messages?start_time=2023-11-14T22:14:00Z&limit=1&offset=1",
        ),
    )
    .await;
    assert_eq!(body["results"]["data"][0]["id"], "M3");
    let (_, body) = call(
        &h.app,
        get("/chat/628222@s.whatsapp.net/messages?search=HELL"),
    )
    .await;
    assert_eq!(body["results"]["data"][0]["id"], "M1");

    // Unknown chat: empty, not an error.
    let (status, body) = call(&h.app, get("/chat/628999@s.whatsapp.net/messages")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["data"], serde_json::json!([]));
    assert_eq!(body["results"]["chat_info"]["name"], "628999");
    assert_eq!(body["results"]["chat_info"]["last_message_time"], "");

    let (status, body) = call(
        &h.app,
        get("/chat/628222@s.whatsapp.net/messages?start_time=yesterday"),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("invalid start_time format")
    );
}

#[tokio::test]
async fn chat_actions_validate_then_need_login() {
    let h = harness().await;
    seed_chats(&h).await;
    let jid = "628222@s.whatsapp.net";
    for path in ["pin", "archive", "disappearing"] {
        // Empty body or bad JSON → 400 BAD_REQUEST.
        let (status, body) = call(&h.app, post_json(&format!("/chat/{jid}/{path}"), "")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], "Invalid request body");
        let (status, _) = call(&h.app, post_json(&format!("/chat/{jid}/{path}"), "{")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, body) = call(
        &h.app,
        post_json(
            &format!("/chat/{jid}/disappearing"),
            r#"{"timer_seconds":5}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "timer_seconds: timer_seconds must be one of: 0 (off), 86400 (24h), 604800 (7d), 7776000 (90d)."
    );
    let (status, body) = call(
        &h.app,
        post_json(&format!("/chat/{jid}/pin"), r#"{"pinned":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // History: count range, then an anchor, then login.
    let (status, body) = call(
        &h.app,
        post_json(&format!("/chat/{jid}/history"), r#"{"count":501}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "count: must be no greater than 500.");
    let (status, body) = call(&h.app, post_json("/chat/628999@s.whatsapp.net/history", "")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "chat has no stored messages yet; nothing to anchor the history sync request on"
    );
    let (status, _) = call(&h.app, post_json(&format!("/chat/{jid}/history"), "")).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// ---- /message/{id}/* ----

#[tokio::test]
async fn message_endpoints_validate_then_need_login() {
    let h = harness().await;
    seed_chats(&h).await;
    for action in [
        "reaction", "revoke", "delete", "update", "read", "played", "star", "unstar", "forward",
    ] {
        let (status, body) = call(&h.app, post_json(&format!("/message/M1/{action}"), "{}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{action}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        let expected = if action == "update" {
            "message: cannot be blank; phone: cannot be blank."
        } else {
            "phone: cannot be blank."
        };
        assert_eq!(body["message"], expected, "{action}");
    }
    let (status, _) = call(&h.app, get("/message/M1/download")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Valid requests reach MustLogin.
    for action in [
        "reaction", "revoke", "delete", "read", "played", "star", "unstar",
    ] {
        let (status, body) = call(
            &h.app,
            post_json(
                &format!("/message/M1/{action}"),
                r#"{"phone":"628222","emoji":"👍"}"#,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
    let (status, _) = call(&h.app, get("/message/M1/download?phone=628222")).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A malformed body is a 500, like GOWA's panic on Bind().Body.
    let (status, body) = call(&h.app, post_json("/message/M1/revoke", "{")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "INTERNAL_SERVER_ERROR");
}

#[tokio::test]
async fn message_update_validation() {
    let h = harness().await;
    let cases = [
        (
            r#"{"phone":"628","message":"x","link":"nope"}"#,
            "link: must be a valid URL.",
        ),
        (
            r#"{"phone":"628","message":"x","media_type":"video"}"#,
            "media_type: must be a valid value.",
        ),
        (
            r#"{"phone":"628","message":"x","media_type":"image","link":"https://a.b"}"#,
            "link: cannot be combined with media_type.",
        ),
    ];
    for (body, message) in cases {
        let (status, res) = call(&h.app, post_json("/message/M1/update", body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(res["message"], message);
    }
}

#[tokio::test]
async fn message_forward_checks_storage_first() {
    use ruwa_gateway::storage::chat::{ChatStore, Message};
    let h = harness().await;
    seed_chats(&h).await;
    ChatStore::new(h.db.clone())
        .store_message(Message {
            id: "C1".into(),
            chat_jid: "628222@s.whatsapp.net".into(),
            device_id: "default".into(),
            sender: "628222@s.whatsapp.net".into(),
            content: "Contact: Bob (62)".into(),
            timestamp: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let forward = |id: &str, body: &str| post_json(&format!("/message/{id}/forward"), body);

    let (status, body) = call(&h.app, forward("NOPE", r#"{"phone":"628333"}"#)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["message"], "message with ID NOPE not found");
    let (status, body) = call(&h.app, forward("C1", r#"{"phone":"628333"}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "unsupported message type for forward");
    let (status, body) = call(&h.app, forward("M1", r#"{"phone":"628333","duration":5}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("duration must be one of")
    );
    let (status, _) = call(&h.app, forward("M1", r#"{"phone":"628333"}"#)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// ---- /group/* ----

async fn expect_login(h: &Harness, req: Request<Body>) {
    let (status, body) = call(&h.app, req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn group_validation_then_login() {
    let h = harness().await;

    // Create: both fields, then each participant, then login.
    expect_validation(
        &h,
        post_json("/group", "{}"),
        "participants: cannot be blank; title: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json("/group", r#"{"title":"T","participants":["62",""]}"#),
        "participants: (1: cannot be blank.).",
    )
    .await;
    expect_login(
        &h,
        post_json("/group", r#"{"title":"T","participants":["62"]}"#),
    )
    .await;

    // Link based endpoints.
    expect_validation(
        &h,
        post_json("/group/join-with-link", "{}"),
        "link: cannot be blank.",
    )
    .await;
    expect_validation(&h, get("/group/info-from-link"), "link: cannot be blank.").await;
    expect_login(&h, get("/group/info-from-link?link=abc")).await;
    expect_login(&h, post_json("/group/join-with-link", r#"{"link":"abc"}"#)).await;

    // group_id required everywhere else.
    expect_validation(&h, get("/group/info"), "group_id: cannot be blank.").await;
    expect_validation(&h, get("/group/invite-link"), "group_id: cannot be blank.").await;
    for path in ["leave", "locked", "announce", "topic"] {
        expect_validation(
            &h,
            post_json(&format!("/group/{path}"), "{}"),
            "group_id: cannot be blank.",
        )
        .await;
        expect_login(
            &h,
            post_json(
                &format!("/group/{path}"),
                r#"{"group_id":"1203632782168851111"}"#,
            ),
        )
        .await;
    }
    expect_login(&h, get("/group/info?group_id=1203632782168851111")).await;
    expect_login(
        &h,
        get("/group/invite-link?group_id=1203632782168851111&reset=true"),
    )
    .await;

    // Participant management.
    for path in [
        "participants",
        "participants/remove",
        "participants/promote",
        "participants/demote",
        "participant-requests/approve",
        "participant-requests/reject",
    ] {
        expect_validation(
            &h,
            post_json(&format!("/group/{path}"), "{}"),
            "group_id: cannot be blank; participants: cannot be blank.",
        )
        .await;
        expect_login(
            &h,
            post_json(
                &format!("/group/{path}"),
                r#"{"group_id":"1203632782168851111","participants":["62811"]}"#,
            ),
        )
        .await;
    }

    // Name: required and at most 25 characters.
    expect_validation(
        &h,
        post_json("/group/name", r#"{"group_id":"1203632782168851111"}"#),
        "name: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json(
            "/group/name",
            r#"{"group_id":"1203632782168851111","name":"abcdefghijklmnopqrstuvwxyz"}"#,
        ),
        "name: the length must be between 1 and 25.",
    )
    .await;
    expect_login(
        &h,
        post_json(
            "/group/name",
            r#"{"group_id":"1203632782168851111","name":"Team"}"#,
        ),
    )
    .await;

    // Form bodies bind the same way (bool as 1/true).
    let form = Request::post("/group/locked")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("group_id=1203632782168851111&locked=1"))
        .unwrap();
    expect_login(&h, form).await;

    // A body that cannot be bound is a 500, as in GOWA.
    let (status, _) = call(&h.app, post_json("/group/locked", "{")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn group_listing_endpoints_reject_empty_id_before_login() {
    let h = harness().await;
    for path in [
        "/group/participants",
        "/group/participants/export",
        "/group/participant-requests",
    ] {
        let (status, body) = call(&h.app, get(path)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], "Group ID cannot be empty");
        expect_login(&h, get(&format!("{path}?group_id=1203632782168851111"))).await;
    }
}

#[tokio::test]
async fn group_photo_validation() {
    let h = harness().await;
    let png = {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    };
    let group = ("group_id", "1203632782168851111");

    let (status, body) = call(
        &h.app,
        multipart(
            "/group/photo",
            &[group],
            Some(("photo", "a.gif", "image/gif", &png)),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "INVALID_IMAGE_FORMAT");
    assert_eq!(
        body["message"],
        "Image validation failed: unsupported image format: image/gif (supported: JPEG, PNG, WebP)"
    );
    let (status, body) = call(
        &h.app,
        multipart(
            "/group/photo",
            &[group],
            Some(("photo", "a.png", "image/png", b"nope")),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "INVALID_IMAGE_FORMAT");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("Image validation failed: invalid image file")
    );

    // Valid photo and photo removal both reach the login check.
    expect_login(
        &h,
        multipart(
            "/group/photo",
            &[group],
            Some(("photo", "a.png", "image/png", &png)),
        ),
    )
    .await;
    expect_login(&h, multipart("/group/photo", &[group], None)).await;
    expect_validation(
        &h,
        multipart("/group/photo", &[], None),
        "group_id: cannot be blank.",
    )
    .await;
}

#[tokio::test]
async fn send_presence_contract() {
    let h = harness().await;
    expect_validation(
        &h,
        post_json("/send/presence", r#"{"type":"away"}"#),
        "type: must be a valid value.",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/chat-presence", "{}"),
        "action: cannot be blank; phone: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json(
            "/send/chat-presence",
            r#"{"phone":"628123","action":"jump"}"#,
        ),
        "action: must be a valid value.",
    )
    .await;
    for (path, body) in [
        ("/send/presence", r#"{"type":"available"}"#),
        (
            "/send/chat-presence",
            r#"{"phone":"628123","action":"start"}"#,
        ),
    ] {
        let (status, resp) = call(&h.app, post_json(path, body)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
        assert_eq!(resp["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn send_sticker_contract() {
    let h = harness().await;
    expect_validation(
        &h,
        post_json("/send/sticker", r#"{"phone":"628"}"#),
        "either Sticker or StickerURL must be provided",
    )
    .await;
    expect_validation(
        &h,
        multipart(
            "/send/sticker",
            &[("phone", "628")],
            Some(("sticker", "a.bmp", "image/bmp", b"BM")),
        ),
        "your sticker is not allowed. please use jpg/jpeg/png/webp/gif",
    )
    .await;
    expect_validation(
        &h,
        multipart(
            "/send/sticker",
            &[
                ("phone", "628"),
                ("sticker_url", "https://example.com/a.png"),
            ],
            Some(("sticker", "a.png", "image/png", b"x")),
        ),
        "cannot provide both Sticker file and StickerURL",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/sticker", r#"{"phone":"628","sticker_url":"nope"}"#),
        "StickerURL must be a valid URL",
    )
    .await;
}

#[tokio::test]
async fn send_poll_contract() {
    let h = harness().await;
    for (body, msg) in [
        (r#"{"phone":"628"}"#, "options: cannot be blank."),
        (
            r#"{"options":["a","b"]}"#,
            "max_answer: cannot be blank; phone: cannot be blank; question: cannot be blank.",
        ),
        (
            r#"{"phone":"628","question":"q","options":["a",""],"max_answer":1}"#,
            "options: (1: cannot be blank.).",
        ),
        (
            r#"{"phone":"628","question":"q","options":["a","b"],"max_answer":3}"#,
            "max_answer: must be no greater than 2.",
        ),
        (
            r#"{"phone":"628","question":"q","options":["a","b"],"max_answer":-1}"#,
            "max_answer: must be no less than 1.",
        ),
        (
            r#"{"phone":"628","question":"q","options":["a","a"],"max_answer":1}"#,
            "options should be unique",
        ),
    ] {
        expect_validation(&h, post_json("/send/poll", body), msg).await;
    }
    let (status, resp) = call(
        &h.app,
        post_json(
            "/send/poll",
            r#"{"phone":"628123","question":"q","options":["a","b"],"max_answer":1}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(resp["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn user_business_and_newsletters_contract() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/user/business-profile")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "phone: cannot be blank.");
    for path in [
        "/user/business-profile?phone=628123",
        "/user/my/newsletters",
    ] {
        let (status, body) = call(&h.app, get(path)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{path}");
    }
}

#[tokio::test]
async fn call_reject_contract() {
    let h = harness().await;
    expect_validation(
        &h,
        post_json("/call/reject", "{}"),
        "call_id: cannot be blank; caller_jid: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json("/call/reject", r#"{"caller_jid":"  ","call_id":"A"}"#),
        "caller_jid: cannot be blank.",
    )
    .await;
    let (status, body) = call(
        &h.app,
        post_json(
            "/call/reject",
            r#"{"caller_jid":"628987654321@s.whatsapp.net","call_id":"A"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn newsletter_contract() {
    let h = harness().await;
    expect_validation(
        &h,
        post_json("/newsletter/follow", "{}"),
        "newsletter_id: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json(
            "/newsletter/follow",
            r#"{"newsletter_id":"628@s.whatsapp.net"}"#,
        ),
        "newsletter_id: must end with @newsletter.",
    )
    .await;
    expect_validation(
        &h,
        post_json("/newsletter/unfollow", "{}"),
        "newsletter_id: cannot be blank.",
    )
    .await;
    for (path, msg) in [
        (
            "/newsletter/info",
            "exactly one of newsletter_id or invite must be provided.",
        ),
        (
            "/newsletter/info?newsletter_id=1@newsletter&invite=abc",
            "exactly one of newsletter_id or invite must be provided.",
        ),
        (
            "/newsletter/info?newsletter_id=628@s.whatsapp.net",
            "newsletter_id: must end with @newsletter.",
        ),
        ("/newsletter/messages", "newsletter_id: cannot be blank."),
        (
            "/newsletter/messages?newsletter_id=1@newsletter&count=101",
            "count: must be no greater than 100.",
        ),
        (
            "/newsletter/messages?newsletter_id=1@newsletter&count=-1",
            "count: must be no less than 1.",
        ),
        (
            "/newsletter/messages/0/download?newsletter_id=1@newsletter",
            "server_id: must be no less than 1.",
        ),
        (
            "/newsletter/messages/abc/download?newsletter_id=1@newsletter",
            "server_id: must be a valid integer.",
        ),
    ] {
        let (status, body) = call(&h.app, get(path)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["message"], msg, "{path}");
    }
    // GOWA `TestNewsletterRoutesRejectMalformedPageParameters`.
    for (query, msg) in [
        ("count=0", "count: must be no less than 1."),
        ("count=", "count: must be an integer."),
        ("count=x", "count: must be an integer."),
        ("before=", "before: must be an integer."),
        ("before=x", "before: must be an integer."),
    ] {
        let path = format!("/newsletter/messages?newsletter_id=1@newsletter&{query}");
        expect_validation(&h, get(&path), msg).await;
    }
    for (method_get, path) in [
        (true, "/newsletter/info?newsletter_id=1@newsletter"),
        (true, "/newsletter/messages?newsletter_id=1@newsletter"),
        (
            true,
            "/newsletter/messages/5/download?newsletter_id=1@newsletter",
        ),
        (false, "/newsletter/follow"),
        (false, "/newsletter/unfollow"),
    ] {
        let req = if method_get {
            get(path)
        } else {
            post_json(path, r#"{"newsletter_id":"1@newsletter"}"#)
        };
        let (status, body) = call(&h.app, req).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{path}");
    }
}

#[tokio::test]
async fn newsletter_message_updates_contract() {
    let h = harness().await;
    const AFTER: &str = "after: must be a message server ID; \
                         WhatsApp does not answer message_updates without it";
    for (query, msg) in [
        ("", format!("{AFTER}; newsletter_id: cannot be blank.")),
        ("newsletter_id=1@newsletter", format!("{AFTER}.")),
        ("newsletter_id=1@newsletter&after=0", format!("{AFTER}.")),
        (
            "newsletter_id=1@newsletter&after=-1&count=101&since=-1",
            "after: must be no less than 1; count: must be no greater than 100; \
             since: must be no less than 0."
                .into(),
        ),
        (
            "newsletter_id=628@s.whatsapp.net&after=1",
            "newsletter_id: must end with @newsletter.".into(),
        ),
        ("count=0", "count: must be no less than 1.".into()),
        ("count=0.5", "count: must be an integer.".into()),
        ("after=", "after: must be an integer.".into()),
        ("after=x", "after: must be an integer.".into()),
        ("since=", "since: must be an integer.".into()),
        ("since=x", "since: must be an integer.".into()),
        (
            "since=9223372036854775808",
            "since: must be an integer.".into(),
        ),
    ] {
        let path = format!("/newsletter/message-updates?{query}");
        expect_validation(&h, get(&path), &msg).await;
    }
    let (status, body) = call(
        &h.app,
        get("/newsletter/message-updates?newsletter_id=1@newsletter&after=1&since=1700000000"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn newsletter_directory_contract() {
    let h = harness().await;
    for (query, msg) in [
        (
            "",
            "country_codes: at least one country code is required to browse the directory.",
        ),
        (
            "country_codes=ID&view=best&limit=51",
            "limit: must be no greater than 50; view: must be a valid value.",
        ),
        (
            "country_codes=ID,IDN&categories=news&categories=cats",
            "categories: (1: must be a valid value.); \
             country_codes: (1: the length must be exactly 2.).",
        ),
        ("search_text=a&limit=-1", "limit: must be no less than 1."),
        ("limit=0", "limit: must be no less than 1."),
        ("limit=", "limit: must be an integer."),
    ] {
        let path = format!("/newsletter/directory?{query}");
        expect_validation(&h, get(&path), msg).await;
    }
    for query in ["limit=x", "limit=1.1"] {
        let path = format!("/newsletter/directory?{query}");
        let (status, body) = call(&h.app, get(&path)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{path}");
        assert_eq!(body["message"], "Invalid request query", "{path}");
    }
    for query in ["country_codes=ID", "search_text=news&categories=NEWS"] {
        let path = format!("/newsletter/directory?{query}");
        let (status, body) = call(&h.app, get(&path)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{path}");
    }
}

#[tokio::test]
async fn newsletter_live_updates_contract() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/newsletter/live-updates")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Success list newsletter live updates");
    assert_eq!(body["results"]["data"], serde_json::json!([]));

    expect_validation(
        &h,
        post_json("/newsletter/live-updates", "{}"),
        "newsletter_id: cannot be blank.",
    )
    .await;
    let (status, body) = call(
        &h.app,
        post_json(
            "/newsletter/live-updates",
            r#"{"newsletter_id":"1@newsletter"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    let delete = |uri: &str| {
        axum::http::Request::builder()
            .method("DELETE")
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let (status, body) = call(&h.app, delete("/newsletter/live-updates")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "newsletter_id: cannot be blank.");
    let (status, body) = call(
        &h.app,
        delete("/newsletter/live-updates?newsletter_id=1@newsletter"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "newsletter_id: no live updates subscription for 1@newsletter."
    );
}

fn in_secs(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[tokio::test]
async fn scheduling_a_send_validates_then_stores_without_a_session() {
    let h = harness().await;
    let at = in_secs(3600);

    // Schedule fields are checked first, with GOWA's messages.
    expect_validation(
        &h,
        post_json(
            "/send/message",
            &format!(r#"{{"phone":"628","message":"x","scheduled_at":"{at}"}}"#),
        ),
        "timezone is required for scheduled sends",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/message", r#"{"phone":"628","message":"x","scheduled_at":"2020-01-01T00:00:00Z","timezone":"UTC"}"#),
        "scheduled_at must be in the future",
    )
    .await;
    expect_validation(
        &h,
        post_json("/send/message", &format!(r#"{{"phone":"628","message":"x","scheduled_at":"{at}","timezone":"UTC","recurrence":"weekly"}}"#)),
        "weekdays are required for weekly recurrence",
    )
    .await;
    // Then the payload goes through the normal send validation.
    expect_validation(
        &h,
        post_json(
            "/send/message",
            &format!(r#"{{"scheduled_at":"{at}","timezone":"UTC"}}"#),
        ),
        "message: cannot be blank; phone: cannot be blank.",
    )
    .await;
    expect_validation(
        &h,
        post_json(
            "/send/chat-presence",
            &format!(
                r#"{{"phone":"628","action":"start","scheduled_at":"{at}","timezone":"UTC"}}"#
            ),
        ),
        "chat presence cannot be scheduled",
    )
    .await;

    // Valid → stored; no WhatsApp session is needed to schedule.
    let (status, body) = call(
        &h.app,
        post_json(
            "/send/message",
            &format!(r#"{{"phone":"+628123","message":"selamat pagi","scheduled_at":"{at}","timezone":"Asia/Jakarta"}}"#),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"], "Message scheduled");
    let id = body["results"]["schedule_id"].as_str().unwrap().to_owned();
    assert_eq!(
        body["results"]["scheduled_at"],
        body["results"]["next_run_at"]
    );
    assert!(body["results"].get("message_id").is_none());

    let (status, body) = call(&h.app, get(&format!("/send/schedules/{id}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Schedule fetched");
    let s = &body["results"];
    assert_eq!(
        (s["status"].as_str(), s["message_type"].as_str()),
        (Some("active"), Some("text"))
    );
    assert_eq!(
        s["phone"], "+628123@s.whatsapp.net",
        "sanitised like GOWA: the JID suffix is added"
    );
    assert_eq!(s["summary"], "selamat pagi");
    assert_eq!(s["timezone"], "Asia/Jakarta");
    assert_eq!(s["recurrence"], "once");

    let (_, body) = call(&h.app, get("/send/schedules")).await;
    assert_eq!(body["message"], "Schedules fetched");
    assert_eq!(
        body["results"]["pagination"],
        serde_json::json!({"limit": 25, "offset": 0, "total": 1})
    );
    let (_, body) = call(
        &h.app,
        get("/send/schedules?search=selamat&message_type=text&status=active"),
    )
    .await;
    assert_eq!(body["results"]["data"].as_array().unwrap().len(), 1);
    let (_, body) = call(&h.app, get("/send/schedules?status=paused")).await;
    assert_eq!(body["results"]["data"], serde_json::json!([]));

    // pause → resume → cancel, with the state rules.
    let post = |action: &str| {
        Request::post(format!("/send/schedules/{id}/{action}"))
            .body(Body::empty())
            .unwrap()
    };
    let (status, body) = call(&h.app, post("pause")).await;
    assert_eq!(
        (status, body["message"].as_str()),
        (StatusCode::OK, Some("Schedule paused"))
    );
    let (status, body) = call(&h.app, post("pause")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "scheduled send cannot be paused while paused"
    );
    let (_, body) = call(&h.app, post("resume")).await;
    assert_eq!(body["message"], "Schedule resumed");
    let (_, body) = call(&h.app, post("cancel")).await;
    assert_eq!(body["message"], "Schedule cancelled");
    let (status, body) = call(&h.app, post("cancel")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "scheduled send cannot be cancelled while cancelled"
    );

    // Unknown ids and bad list filters.
    let (status, body) = call(&h.app, get("/send/schedules/nope")).await;
    assert_eq!(
        (status, body["code"].as_str(), body["message"].as_str()),
        (
            StatusCode::NOT_FOUND,
            Some("NOT_FOUND"),
            Some("scheduled send not found")
        )
    );
    for (path, msg) in [
        (
            "/send/schedules?limit=101",
            "limit must be between 1 and 100",
        ),
        (
            "/send/schedules?status=bogus",
            "status: must be a valid value.",
        ),
        (
            "/send/schedules?message_type=bogus",
            "message_type: must be a valid value.",
        ),
        ("/send/schedules?offset=-1", "offset must be >= 0"),
    ] {
        let (status, body) = call(&h.app, get(path)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["message"], msg, "{path}");
    }
}

#[tokio::test]
async fn scheduling_accepts_forms_with_repeated_weekdays_and_uploads() {
    let h = harness().await;
    let at = in_secs(3600);
    let (status, body) = call(
        &h.app,
        multipart(
            "/send/image",
            &[
                ("phone", "628123"),
                ("caption", "weekly"),
                ("scheduled_at", &at),
                ("timezone", "UTC"),
                ("recurrence", "weekly"),
                ("weekdays", "1"),
                ("weekdays", "3"),
                ("occurrence_limit", "4"),
            ],
            Some(("image", "a.png", "image/png", b"\x89PNG")),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["results"]["schedule_id"].as_str().unwrap();
    let (_, body) = call(&h.app, get(&format!("/send/schedules/{id}"))).await;
    let s = &body["results"];
    assert_eq!(s["message_type"], "image");
    assert_eq!(s["summary"], "weekly");
    assert_eq!(s["weekdays"], serde_json::json!([1, 3]));
    assert_eq!(s["occurrence_limit"], 4);

    // The upload is held until the schedule ends, and removed on cancel.
    let stored = h._dir.path().join("storages/scheduled").join(id);
    assert!(stored.join("image-a.png").is_file());
    let (status, _) = call(
        &h.app,
        Request::post(format!("/send/schedules/{id}/cancel"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!stored.exists());

    // An unsupported upload is refused before anything is stored.
    expect_validation(
        &h,
        multipart(
            "/send/image",
            &[("phone", "628"), ("scheduled_at", &at), ("timezone", "UTC")],
            Some(("image", "a.gif", "image/gif", b"GIF89a")),
        ),
        "your image is not allowed. please use jpg/jpeg/png",
    )
    .await;
}

#[tokio::test]
async fn forward_can_be_scheduled_after_the_storage_checks() {
    use ruwa_gateway::storage::chat::{ChatStore, Message};
    let h = harness().await;
    seed_chats(&h).await;
    ChatStore::new(h.db.clone())
        .store_message(Message {
            id: "C1".into(),
            chat_jid: "628222@s.whatsapp.net".into(),
            device_id: "default".into(),
            sender: "628222@s.whatsapp.net".into(),
            content: "Contact: Bob (62)".into(),
            timestamp: 1,
            ..Default::default()
        })
        .await
        .unwrap();
    let at = in_secs(3600);
    let forward = |id: &str, extra: &str| {
        post_json(
            &format!("/message/{id}/forward"),
            &format!(r#"{{"phone":"628333","scheduled_at":"{at}","timezone":"UTC"{extra}}}"#),
        )
    };

    // Unlike an immediate forward, a missing source is a 400 here.
    expect_validation(&h, forward("NOPE", ""), "message with ID NOPE not found").await;
    expect_validation(
        &h,
        forward("C1", ""),
        "unsupported message type for forward",
    )
    .await;
    expect_validation(
        &h,
        forward("M1", r#","duration":5"#),
        "duration must be one of: 0 (no expiry), 86400 (24h), 604800 (7d), 7776000 (90d)",
    )
    .await;
    // Schedule fields are checked before the message is looked up.
    expect_validation(
        &h,
        post_json(
            "/message/NOPE/forward",
            &format!(r#"{{"phone":"628333","scheduled_at":"{at}"}}"#),
        ),
        "timezone is required for scheduled sends",
    )
    .await;

    let (status, body) = call(&h.app, forward("M1", r#","force_reupload":true"#)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"], "Message scheduled");
    let id = body["results"]["schedule_id"].as_str().unwrap();
    let (_, body) = call(&h.app, get(&format!("/send/schedules/{id}"))).await;
    let s = &body["results"];
    assert_eq!(s["message_type"], "forward");
    assert_eq!(s["summary"], "Forwarded message");
    assert_eq!(s["status"], "active");
    let (_, body) = call(&h.app, get("/send/schedules?message_type=forward")).await;
    assert_eq!(body["results"]["pagination"]["total"], 1);

    // Without schedule fields it is still an immediate forward.
    let (status, _) = call(
        &h.app,
        post_json("/message/M1/forward", r#"{"phone":"628333"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn v10_app_info_and_prometheus_metrics() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/app/info")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["login_code_body"], true);
    assert_eq!(body["results"]["device_proxy"], true);
    assert_eq!(body["results"]["scheduled_sends"], true);
    assert_eq!(body["results"]["statics_require_auth"], false);
    assert_eq!(body["results"]["voip"]["enabled"], false);
    assert_eq!(body["results"]["voice_calls"], false);
    // Every `results` property of the OpenAPI 10.8.0 schema is present: GOWA
    // clients treat a missing flag as unavailable.
    for key in [
        "version",
        "os",
        "base_path",
        "statics_require_auth",
        "max_file_size",
        "max_video_size",
        "max_image_size",
        "chatwoot_enabled",
        "remove_avatar",
        "newsletter_management",
        "profile_about",
        "group_membership_settings",
        "poll_vote",
        "chat_mute",
        "delete_chat",
        "status_styling",
        "custom_link_preview",
        "blast_sends",
        "scheduled_sends",
        "device_proxy",
        "login_code_body",
        "chatwoot_device_auto_create",
        "labels",
        "voip",
        "voice_calls",
        "video_calls",
        "call_media",
        "webhook_headers",
    ] {
        assert!(body["results"].get(key).is_some(), "missing {key}");
    }
    assert_eq!(body["results"]["webhook_headers"], true);
    // Features ruwa does not have yet stay off.
    assert_eq!(body["results"]["video_calls"], false);
    assert_eq!(body["results"]["blast_sends"], true);

    let (status, text) = raw(&h.app, get("/metrics")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains("gowa_device_connected{device_id=\"default\"} 0"));
    assert!(text.contains("gowa_webhook_deliveries_total{result=\"success\"}"));
    assert!(text.contains("gowa_send_idempotent_replays_total"));
}

#[tokio::test]
async fn v10_device_proxy_roundtrip_and_validation() {
    let h = harness().await;
    let (status, body) = call(&h.app, get("/devices/default/proxy")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["proxy_url"], "");
    assert_eq!(body["results"]["effective_proxy_url"], "");

    let (status, body) = call(
        &h.app,
        req(
            "PUT",
            "/devices/default/proxy",
            r#"{"proxy_url":"socks5://alice:secret@proxy.example.com:1080"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let masked = body["results"]["proxy_url"].as_str().unwrap();
    assert!(
        !masked.contains("secret"),
        "credentials must be masked: {masked}"
    );
    assert!(masked.contains("proxy.example.com:1080"));

    // Invalid proxy scheme rejected with 400.
    let (status, _) = call(
        &h.app,
        req(
            "PUT",
            "/devices/default/proxy",
            r#"{"proxy_url":"ftp://bad"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn v10_strict_pagination_and_new_endpoints() {
    let h = harness().await;
    // Empty/zero limit rejected with 400 on DB lists.
    assert_eq!(
        call(&h.app, get("/chats?limit=0")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&h.app, get("/chats?limit=")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&h.app, get("/chats?archived=")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&h.app, get("/call/logs?limit=0")).await.0,
        StatusCode::BAD_REQUEST
    );

    // /call/logs returns v10 paginated empty list.
    let (status, body) = call(&h.app, get("/call/logs")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["data"], serde_json::json!([]));
    assert_eq!(body["results"]["pagination"]["limit"], 25);
    assert_eq!(body["results"]["pagination"]["total"], 0);

    // New endpoints require login (409 DEVICE_NOT_READY).
    let (status, body) = call(
        &h.app,
        post_json("/chat/628123@s.whatsapp.net/read", r#"{"read":false}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    let (status, body) = call(
        &h.app,
        post_json("/message/M1/pin", r#"{"phone":"628123","duration":86400}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    let (status, body) = call(&h.app, post_json("/user/block", r#"{"phone":"628123"}"#)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    let (status, body) = call(&h.app, get("/user/my/blocklist")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn v10_voip_routes_gated_by_config_and_status() {
    // Default harness has voip_enabled = false → /call/status is 404.
    let h = harness().await;
    assert_eq!(
        call(&h.app, get("/call/status")).await.0,
        StatusCode::NOT_FOUND
    );

    // Build router with voip_enabled = true and statics_require_auth = true.
    let dir = tempfile::tempdir().unwrap();
    let qr_dir = dir.path().join("statics/qrcode");
    std::fs::create_dir_all(&qr_dir).unwrap();
    std::fs::write(qr_dir.join("probe.png"), b"png").unwrap();
    let db = ruwa_gateway::storage::Db::open(":memory:").unwrap();
    let devices = ruwa_gateway::device::DeviceManager::bootstrap(
        ruwa_gateway::device::DeviceOptions {
            root: dir.path().join("storages/devices"),
            qr_dir,
            os: "Chrome".into(),
            media_dir: dir.path().join("statics/media"),
            auto_download_media: false,
            ignore_status_media: false,
            all_device_receipts: false,
            auto_reject_call: false,
            auto_mark_read: false,
            auto_reply: String::new(),
            presence: Default::default(),
            proxy: None,
            include_outgoing: false,
            include_raw: false,
            create_default: true,
            restore_paired: true,
            full_history: None,
            pacing: None,
        },
        db.clone(),
        ruwa_gateway::webhook::Dispatcher::new(Default::default()).unwrap(),
        None,
    )
    .await
    .unwrap();
    let state = AppState {
        scheduler: ruwa_gateway::usecase::schedule::ScheduleService::new(
            ruwa_gateway::storage::schedule::ScheduleStore::new(db.clone()),
            dir.path().join("storages/scheduled"),
        ),
        blasts: ruwa_gateway::usecase::blast::BlastService::new(
            devices.clone(),
            dir.path().join("storages/blasts"),
        ),
        call_logs: devices.call_logs().clone(),
        idempotency: ruwa_gateway::http::idempotency::IdempotencyCache::new(),
        voip: devices.voip().clone(),
        ui: ruwa_gateway::ui::UiAsset::new(ruwa_gateway::ui::UiConfig {
            enabled: false,
            auto_update: false,
            repo: String::new(),
            asset_name: String::new(),
            update_interval: std::time::Duration::from_secs(3600),
            github_token: String::new(),
            pinned_sha256: String::new(),
            api_base: String::new(),
            cache_dir: dir.path().join("storages/ui"),
        }),
        credentials: Arc::new(cred()),
        devices,
        settings: Arc::new(Settings {
            os: "Chrome".into(),
            base_path: String::new(),
            cors_allowed_origins: vec![],
            trusted_origins: vec![],
            trusted_proxies: vec![],
            statics_require_auth: true,
            voip_enabled: true,
        }),
    };
    let app = router(state);

    // APP_STATICS_REQUIRE_AUTH=true blocks unauthenticated /statics.
    assert_eq!(
        raw(&app, get("/statics/qrcode/probe.png")).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        raw(&app, authed(get("/statics/qrcode/probe.png"))).await.0,
        StatusCode::OK
    );

    // /app/info advertises native VoIP.
    let (status, body) = call(&app, authed(get("/app/info"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["voip"]["enabled"], true);
    assert_eq!(body["results"]["voip"]["state"], "available");
    assert_eq!(body["results"]["voice_calls"], true);

    // /call/status returns idle (with or without details=true; invalid details is 400).
    let (status, body) = call(&app, authed(get("/call/status"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["state"], "idle");
    assert!(body["results"].get("details").is_none());
    let (status, body) = call(&app, authed(get("/call/status?details=true"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["state"], "idle");
    assert!(body["results"].get("details").is_none());
    let (status, body) = call(&app, authed(get("/call/status?details=maybe"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");

    // /call/audio without WebSocket upgrade returns 426.
    assert_eq!(
        raw(
            &app,
            authed(get("/call/audio?device_id=default&call_id=c1"))
        )
        .await
        .0,
        StatusCode::UPGRADE_REQUIRED
    );

    // /call/recording when none exists returns 404.
    assert_eq!(
        call(&app, authed(get("/call/recording?call_id=missing")))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

// ---- Browser origin guard (APP_TRUSTED_ORIGINS) ----

fn with(mut req: Request<Body>, headers: &[(&'static str, &'static str)]) -> Request<Body> {
    for (k, v) in headers {
        req.headers_mut().insert(*k, v.parse().unwrap());
    }
    req
}

const BROWSER: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/130.0 Safari/537.36";

#[tokio::test]
async fn cross_site_mutation_is_blocked() {
    let h = harness().await;
    let send = || post_json("/send/message", r#"{"phone":"","message":""}"#);
    let blocked = |headers: &'static [(&'static str, &'static str)]| {
        let app = h.app.clone();
        async move {
            let (status, body) = call(&app, with(send(), headers)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
            assert_eq!(body["code"], "CROSS_SITE_REQUEST_BLOCKED");
            assert_eq!(body["message"], "browser request origin is not allowed");
            assert!(body.get("results").is_none());
        }
    };
    blocked(&[("host", "gowa.example"), ("origin", "https://evil.example")]).await;
    blocked(&[
        ("host", "gowa.example"),
        ("referer", "https://evil.example/x"),
    ])
    .await;
    blocked(&[("host", "gowa.example"), ("sec-fetch-site", "cross-site")]).await;
    blocked(&[("host", "gowa.example"), ("sec-fetch-site", "same-site")]).await;
    blocked(&[("host", "gowa.example"), ("origin", "null")]).await;

    // Allowed: no browser headers, own host (either scheme), same-origin metadata.
    for headers in [
        &[("host", "gowa.example")][..],
        &[("host", "gowa.example"), ("origin", "http://gowa.example")],
        &[("host", "gowa.example"), ("origin", "https://gowa.example")],
        &[
            ("host", "gowa.example"),
            ("referer", "http://gowa.example/"),
        ],
        &[
            ("host", "gowa.example"),
            ("sec-fetch-site", "same-origin"),
            ("user-agent", BROWSER),
        ],
    ] {
        let (status, _) = call(&h.app, with(send(), headers)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{headers:?}");
    }

    // Reads are not guarded.
    let (status, _) = call(
        &h.app,
        with(get("/devices"), &[("origin", "https://evil.example")]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn mutating_gets_are_guarded() {
    let h = harness().await;
    let evil = [("host", "gowa.example"), ("origin", "https://evil.example")];
    let (status, _) = call(&h.app, with(get("/devices/default/login"), &evil)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &h.app,
        with(get("/group/invite-link?group_id=1&reset=true"), &evil),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Reading the invite link is not a mutation.
    let (status, _) = call(&h.app, with(get("/group/invite-link?group_id=1"), &evil)).await;
    assert_ne!(status, StatusCode::FORBIDDEN);
    // A browser login with no referrer and no Fetch Metadata is refused;
    // curl/n8n-style clients and a typed URL are not.
    let (status, _) = call(
        &h.app,
        with(get("/devices/default/login"), &[("user-agent", BROWSER)]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for headers in [
        &[("user-agent", "curl/8.7.1")][..],
        &[("user-agent", BROWSER), ("sec-fetch-site", "none")],
    ] {
        let (status, _) = raw(&h.app, with(get("/devices/default/login"), headers)).await;
        assert_ne!(status, StatusCode::FORBIDDEN, "{headers:?}");
    }
}

#[tokio::test]
async fn basic_auth_runs_before_the_origin_guard() {
    let h = harness_with(cred(), "/gowa", &[]).await;
    let evil = [("origin", "https://evil.example")];
    let (status, _) = raw(&h.app, with(post_json("/gowa/send/message", "{}"), &evil)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = call(
        &h.app,
        authed(with(post_json("/gowa/send/message", "{}"), &evil)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "CROSS_SITE_REQUEST_BLOCKED");
    // Under a base path the login GET is still recognised.
    let (status, _) = raw(
        &h.app,
        authed(with(get("/gowa/devices/default/login"), &evil)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn chat_mute_checks_json_then_validates_then_needs_login() {
    // GOWA v10.7.0 `POST /chat/{chat_jid}/mute`.
    let h = harness().await;
    let uri = "/chat/628123456789@s.whatsapp.net/mute";
    let form = Request::post(uri)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("muted=true"))
        .unwrap();
    let (status, body) = call(&h.app, form).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "Content-Type must be application/json");
    for (payload, message) in [
        ("{not json", "Invalid request body"),
        (
            r#"{"muted":true,"duration_seconds":null}"#,
            "duration_seconds cannot be null; omit it or send 0 to mute always",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], message);
    }
    for (payload, message) in [
        ("{}", "muted: is required."),
        (
            r#"{"muted":true,"duration_seconds":60}"#,
            "duration_seconds must be one of: 28800 (8h), 604800 (1 week), 0 (always)",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], message);
    }
    let (status, body) = call(&h.app, post_json(uri, r#"{"muted":true}"#)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn chat_delete_validates_then_needs_login() {
    // GOWA v10.5.0 `POST /chat/{chat_jid}/delete`, no body.
    let h = harness().await;
    let post = |uri: &str| Request::post(uri).body(Body::empty()).unwrap();
    let (status, body) = call(&h.app, post("/chat/status@broadcast/delete")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "chat_jid: must be in a valid format.");
    // GOWA `SanitizePhone`: a bare number gets `@s.whatsapp.net`.
    for jid in [
        "628123456789",
        "628123456789@s.whatsapp.net",
        "123@lid",
        "120363000000000001@g.us",
    ] {
        let (status, body) = call(&h.app, post(&format!("/chat/{jid}/delete"))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{jid}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn group_member_add_mode_and_join_approval_validate_then_need_login() {
    // GOWA v10.6.0 `POST /group/member-add-mode` and `/group/join-approval`.
    let h = harness().await;
    for (uri, payload, message) in [
        (
            "/group/member-add-mode",
            r#"{"group_id":"120363@g.us","member_add_mode":"everyone"}"#,
            "member_add_mode: must be a valid value.",
        ),
        (
            "/group/member-add-mode",
            "{}",
            "group_id: cannot be blank; member_add_mode: cannot be blank.",
        ),
        (
            "/group/member-add-mode",
            r#"{"group_id":"628123@s.whatsapp.net","member_add_mode":"admin_add"}"#,
            "group_id: must be in a valid format.",
        ),
        (
            "/group/join-approval",
            r#"{"group_id":"120363@g.us","join_approval":null}"#,
            "join_approval: is required.",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], message);
    }
    for (uri, payload) in [
        (
            "/group/member-add-mode",
            r#"{"group_id":"120363@g.us","member_add_mode":"all_member_add"}"#,
        ),
        (
            "/group/join-approval",
            r#"{"group_id":"120363@g.us","join_approval":false}"#,
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn my_groups_participants_must_be_a_boolean() {
    // GOWA v10.8.0 `GET /user/my/groups?participants=`.
    let h = harness().await;
    let (status, body) = call(&h.app, get("/user/my/groups?participants=yes")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    assert_eq!(body["message"], "participants: must be a boolean.");
    let (status, body) = call(&h.app, get("/user/my/groups?participants=true&search=x")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");
}

#[tokio::test]
async fn newsletter_create_and_mute_validate_then_need_login() {
    // GOWA v10.6.0 `POST /newsletter/create`, `/newsletter/mute`, `/newsletter/unmute`.
    let h = harness().await;
    for (uri, payload, message) in [
        (
            "/newsletter/create",
            r#"{"name":"  "}"#,
            "name: cannot be blank.",
        ),
        (
            "/newsletter/create",
            "{bad",
            "Invalid newsletter request body",
        ),
        ("/newsletter/mute", "{}", "newsletter_id: cannot be blank."),
        (
            "/newsletter/unmute",
            r#"{"newsletter_id":"123@g.us"}"#,
            "newsletter_id: must end with @newsletter.",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], message);
    }
    for (uri, payload) in [
        (
            "/newsletter/create",
            r#"{"name":"Kabar","description":"x"}"#,
        ),
        ("/newsletter/mute", r#"{"newsletter_id":"123@newsletter"}"#),
        (
            "/newsletter/unmute",
            r#"{"newsletter_id":"123@newsletter"}"#,
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn link_preview_and_status_styling_validate_then_need_login() {
    // GOWA v10.6.0 custom link previews and text status styling.
    let h = harness().await;
    for (uri, payload, message) in [
        (
            "/send/link",
            r#"{"phone":"628123456789","link":"https://example.com","caption":"c","preview_thumbnail_url":"file:///etc/passwd"}"#,
            "preview_thumbnail_url: must be a valid URL.",
        ),
        (
            "/send/message",
            r##"{"phone":"628123456789","message":"hi","background_color":"#000000"}"##,
            "text styling requires phone status@broadcast or as_group_status",
        ),
        (
            "/send/message",
            r##"{"phone":"status@broadcast","message":"hi","text_color":"red"}"##,
            "status colors must use #RRGGBB",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR");
        assert_eq!(body["message"], message);
    }
    for (uri, payload) in [
        (
            "/send/link",
            r#"{"phone":"628123456789","link":"https://example.com","caption":"c","preview_title":"Makan siang"}"#,
        ),
        (
            "/send/message",
            r##"{"phone":"status@broadcast","message":"hi","background_color":"#1E6E4F","font":"SYSTEM_BOLD"}"##,
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{payload}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn poll_vote_validates_then_needs_login() {
    // GOWA v10.5.0 `POST /message/{message_id}/poll-vote`.
    let h = harness().await;
    let uri = "/message/3EB0POLL/poll-vote";
    for (payload, message) in [
        ("{}", "options: is required; phone: cannot be blank."),
        (
            r#"{"phone":"628123456789","options":null}"#,
            "options: is required.",
        ),
        (
            r#"{"phone":"628123456789","options":["Pizza",""]}"#,
            "options: (1: cannot be blank.).",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{payload}");
        assert_eq!(body["message"], message, "{payload}");
    }
    // An empty list withdraws the vote: valid, so the device is next.
    for payload in [
        r#"{"phone":"628123456789","options":[]}"#,
        r#"{"phone":"628123456789","options":["Pizza"]}"#,
    ] {
        let (status, body) = call(&h.app, post_json(uri, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{payload}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn send_interactive_validates_then_needs_login() {
    // GOWA `POST /send/interactive`.
    let h = harness().await;
    let uri = "/send/interactive";
    let reply = r#"{"name":"quick_reply","params":{"display_text":"Confirm","id":"confirm"}}"#;
    for (payload, message) in [
        (
            "{}".to_owned(),
            "body: cannot be blank; phone: cannot be blank.",
        ),
        (
            r#"{"phone":"08123","body":"Hi"}"#.to_owned(),
            "phone number must be in international format (should not start with 0). For Indonesian numbers, use 62xxx format instead of 08xxx",
        ),
        (
            r#"{"phone":"628123456789","body":"Hi"}"#.to_owned(),
            "provide either buttons or cards, not both",
        ),
        (
            r#"{"phone":"628123456789","body":"Hi","buttons":[{"name":"quick_reply"}]}"#.to_owned(),
            "button params must be a JSON object (max 16384 bytes)",
        ),
        (
            format!(
                r#"{{"phone":"628123456789","body":"Hi","cards":[{{"body":"A","buttons":[{reply}]}}]}}"#
            ),
            "carousel needs 2–10 cards",
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, &payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{payload}");
        assert_eq!(body["message"], message, "{payload}");
    }
    // The OpenAPI example and a carousel are valid, so the device is next.
    for payload in [
        format!(r#"{{"phone":"628123456789","body":"Confirm your order?","buttons":[{reply}]}}"#),
        format!(
            r#"{{"phone":"628123456789","body":"Hi","buttons":null,"cards":[{{"body":"A","buttons":[{reply}]}},{{"body":"B","buttons":[{reply}]}}]}}"#
        ),
    ] {
        let (status, body) = call(&h.app, post_json(uri, &payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{payload}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn labels_validate_then_need_login() {
    // GOWA v10.6.0 `/labels*` and `POST /chat/{chat_jid}/label`.
    let h = harness().await;
    // No session: storage knows no labels yet.
    let (status, body) = call(&h.app, get("/labels")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["message"], "Success get labels");
    assert_eq!(
        body["results"],
        serde_json::json!({"data": [], "pagination": {"limit": 0, "offset": 0, "total": 0}})
    );
    let (status, _) = call(&h.app, get("/labels?limit=101")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let send = |method: &str, uri: &str, body: &'static str| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    for (method, uri, payload, code, message) in [
        (
            "POST",
            "/labels",
            "{bad",
            "VALIDATION_ERROR",
            "Invalid request body",
        ),
        (
            "POST",
            "/labels",
            "{}",
            "VALIDATION_ERROR",
            "name: cannot be blank.",
        ),
        (
            "POST",
            "/labels",
            r#"{"name":"VIP","color":20}"#,
            "VALIDATION_ERROR",
            "color: must be no greater than 19.",
        ),
        (
            "PATCH",
            "/labels/1",
            "{}",
            "VALIDATION_ERROR",
            "name or color is required",
        ),
        (
            "PATCH",
            "/labels/1",
            r#"{"name":"  "}"#,
            "VALIDATION_ERROR",
            "name: must not be blank.",
        ),
        (
            "POST",
            "/chat/628123456789@s.whatsapp.net/label",
            "{bad",
            "VALIDATION_ERROR",
            "Invalid request body",
        ),
        (
            "POST",
            "/chat/628123456789@s.whatsapp.net/label",
            "{}",
            "VALIDATION_ERROR",
            "label_id: cannot be blank; labeled: is required.",
        ),
    ] {
        let (status, body) = call(&h.app, send(method, uri, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri} {payload}");
        assert_eq!(body["code"], code, "{method} {uri} {payload}");
        assert_eq!(body["message"], message, "{method} {uri} {payload}");
    }
    for (method, uri, payload) in [
        ("POST", "/labels", r#"{"name":"VIP","color":3}"#),
        ("PATCH", "/labels/1", r#"{"color":3}"#),
        ("DELETE", "/labels/1", ""),
        (
            "POST",
            "/chat/628123456789@s.whatsapp.net/label",
            r#"{"label_id":"1","labeled":false}"#,
        ),
    ] {
        let (status, body) = call(&h.app, send(method, uri, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}");
        assert_eq!(body["code"], "DEVICE_NOT_READY");
    }
}

#[tokio::test]
async fn chats_label_filter_and_include_labels() {
    let h = harness().await;
    seed_chats(&h).await;
    // No label carries any stored chat yet.
    let (status, body) = call(&h.app, get("/chats?label_id=5")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["pagination"]["total"], 0);
    // include_labels leaves `labels` out of chats without labels.
    let (_, body) = call(&h.app, get("/chats?include_labels=true")).await;
    let data = body["results"]["data"].as_array().unwrap();
    assert_eq!(data.len(), 3);
    assert!(data.iter().all(|c| c.get("labels").is_none()));
    let (status, body) = call(
        &h.app,
        get("/chat/628222@s.whatsapp.net/messages?include_labels=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["results"]["chat_info"].get("labels").is_none());
    let (status, _) = call(&h.app, get("/chats?include_labels=maybe")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn blast_form(uri: &str, fields: &[(&str, &str)], csv: &str) -> Request<Body> {
    let file = ("recipients_csv", "people.csv", "text/csv", csv.as_bytes());
    multipart(uri, fields, Some(file))
}

const BLAST_CSV: &str = "phone,name\n12025550101,Sam\n12025550102,Ana\n";
const BLAST_FIELDS: [(&str, &str); 4] = [
    ("name", "Appointments"),
    ("message_type", "text"),
    ("template", "Hi {{name}}"),
    ("interval_seconds", "5"),
];

#[tokio::test]
async fn blast_lifecycle_contract() {
    let h = harness_paired(vec![], "", &["a"], "15550000000@s.whatsapp.net").await;

    let (status, body) = call(&h.app, blast_form("/send/blasts/preview", &[], BLAST_CSV)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        serde_json::json!({
            "code": "SUCCESS",
            "message": "Blast preview generated",
            "results": {
                "total": 2, "valid": 2, "invalid": 0, "estimated_duration_seconds": 2,
                "variables": ["phone", "name"], "previews": [], "errors": [],
            }
        })
    );

    let (_, body) = call(
        &h.app,
        blast_form("/send/blasts/preview", &BLAST_FIELDS, BLAST_CSV),
    )
    .await;
    let sender_ref = body["results"]["sender_ref"].as_str().unwrap().to_owned();
    assert_eq!(
        body["results"]["previews"][0],
        serde_json::json!({"phone": "12025550101", "message": "Hi Sam"})
    );

    // The same reference on the device, and in the list only when asked for.
    let (_, body) = call(&h.app, get("/devices/a")).await;
    assert_eq!(body["results"]["sender_ref"], sender_ref.as_str());
    let (_, body) = call(&h.app, get("/devices?include_sender_ref=true")).await;
    assert_eq!(
        body["results"]["data"][0]["sender_ref"],
        sender_ref.as_str()
    );
    let (_, body) = call(&h.app, get("/devices")).await;
    assert!(body["results"]["data"][0].get("sender_ref").is_none());

    let mut fields = BLAST_FIELDS.to_vec();
    fields.push(("sender_ref", &sender_ref));
    let create = |key: &str| {
        let mut req = blast_form("/send/blasts", &fields, BLAST_CSV);
        req.headers_mut()
            .insert("idempotency-key", key.parse().unwrap());
        req
    };
    let (status, body) = call(&h.app, create("k1")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["message"], "Blast created");
    let blast = body["results"].clone();
    let id = blast["id"].as_str().unwrap().to_owned();
    for (key, value) in [("total", 2), ("pending", 2), ("sending", 0), ("sent", 0)] {
        assert_eq!(blast[key], value);
    }
    assert_eq!(blast["status"], "queued");
    assert_eq!(blast["interval_seconds"], 5);
    let (_, replay) = call(&h.app, create("k1")).await;
    assert_eq!(replay["results"]["id"], id.as_str());

    let (_, body) = call(&h.app, get("/send/blasts?status=queued")).await;
    assert_eq!(body["message"], "Blasts fetched");
    assert_eq!(body["results"]["data"][0], blast);
    assert_eq!(
        body["results"]["pagination"],
        serde_json::json!({"total": 1, "limit": 25, "offset": 0})
    );
    let (_, body) = call(&h.app, get(&format!("/send/blasts/{id}"))).await;
    assert_eq!(body["message"], "Blast fetched");
    let (_, body) = call(
        &h.app,
        get(&format!("/send/blasts/{id}/recipients?limit=1&offset=1")),
    )
    .await;
    assert_eq!(body["message"], "Blast recipients fetched");
    assert_eq!(
        body["results"],
        serde_json::json!({
            "data": [{"row": 3, "phone": "12025550102", "message": "Hi Ana", "status": "pending"}],
            "pagination": {"total": 2, "limit": 1, "offset": 1},
        })
    );

    for (action, expected) in [
        ("pause", "paused"),
        ("resume", "queued"),
        ("cancel", "cancelled"),
    ] {
        let uri = format!("/send/blasts/{id}/{action}");
        let (status, body) = call(&h.app, post_json(&uri, "")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["message"], "Blast updated");
        assert_eq!(body["results"]["status"], expected);
    }
    expect_validation(
        &h,
        post_json(&format!("/send/blasts/{id}/pause"), ""),
        "cannot pause this blast in its current state",
    )
    .await;

    // Deleting the slot forgets its Blasts, even when the name is reused.
    let (status, _) = call(
        &h.app,
        Request::delete("/devices/a").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    call(&h.app, post_json("/devices", r#"{"device_id":"a"}"#)).await;
    let (_, body) = call(&h.app, get("/send/blasts")).await;
    assert_eq!(body["results"]["pagination"]["total"], 0);
}

#[tokio::test]
async fn blast_request_errors() {
    let h = harness().await;
    let form = "send one recipients_csv file using multipart/form-data";
    expect_validation(&h, post_json("/send/blasts", "{}"), form).await;
    expect_validation(&h, multipart("/send/blasts", &BLAST_FIELDS, None), form).await;
    let uri = "/send/blasts/preview";
    for (fields, message) in [
        (&[("name", "a"), ("name", "b")][..], "duplicate blast field"),
        (&[("phone", "1")][..], "unexpected blast form field"),
        (
            &[("sender_ref", "x")][..],
            "sender_ref must be the value from a full preview",
        ),
        (
            &[("scheduled_at", " ")][..],
            "scheduled_at must be a future RFC3339 timestamp or omitted",
        ),
        (
            &[("interval_seconds", "2.5")][..],
            "interval_seconds must be an integer",
        ),
    ] {
        expect_validation(&h, blast_form(uri, fields, BLAST_CSV), message).await;
    }
    for (query, message) in [
        ("limit=0", "limit: must be no less than 1."),
        ("limit=x", "limit: must be an integer."),
        ("limit=1001", "Limit: must be no greater than 1000."),
        ("status=sent", "Status: must be a valid value."),
    ] {
        expect_validation(&h, get(&format!("/send/blasts?{query}")), message).await;
    }

    // An unpaired slot can preview but not create.
    let (status, body) = call(&h.app, blast_form(uri, &BLAST_FIELDS, BLAST_CSV)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["results"].get("sender_ref").is_none());
    let (status, body) = call(&h.app, blast_form("/send/blasts", &BLAST_FIELDS, BLAST_CSV)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    let (status, body) = call(&h.app, get("/send/blasts/nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "blast not found");

    for keys in [&[""][..], &["a", "a"][..]] {
        let mut req = blast_form("/send/blasts", &BLAST_FIELDS, BLAST_CSV);
        for key in keys {
            req.headers_mut()
                .append("idempotency-key", key.parse().unwrap());
        }
        let (status, body) = call(&h.app, req).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "INVALID_IDEMPOTENCY_KEY");
    }
}

#[tokio::test]
async fn blast_device_header_keeps_a_raw_plus() {
    let h = harness_with(vec![], "/gowa", &["a+b", "a b"]).await;
    let ask = |uri: &str| {
        Request::get(uri)
            .header("x-device-id", "a+b")
            .body(Body::empty())
            .unwrap()
    };
    let (status, _) = call(&h.app, ask("/gowa/send/blasts")).await;
    assert_eq!(status, StatusCode::OK);
    call(
        &h.app,
        Request::delete("/gowa/devices/a%2Bb")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (status, body) = call(&h.app, ask("/gowa/send/blasts")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["results"]["device_id"], "a+b");
    // Everywhere else a raw plus is a space.
    let (status, _) = call(&h.app, ask("/gowa/send/schedules")).await;
    assert_eq!(status, StatusCode::OK);
}

fn bearer(mut req: Request<Body>, key: &str) -> Request<Body> {
    req.headers_mut()
        .insert("authorization", format!("Bearer {key}").parse().unwrap());
    req
}

#[tokio::test]
async fn device_api_key_lifecycle_scopes_and_statics() {
    // 1. Missing APP_STATICS_REQUIRE_AUTH or APP_BASIC_AUTH -> 403 DEVICE_API_NOT_CONFIGURED.
    let open = harness_with(cred(), "", &["a"]).await;
    let (status, body) = call(
        &open.app,
        authed(req(
            "POST",
            "/devices/a/api-key",
            r#"{"scopes":["whatsapp:read"]}"#,
        )),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "DEVICE_API_NOT_CONFIGURED");

    let h = harness_secure(cred(), &["a", "b"]).await;

    // 2. Scope validation and conflicts.
    for payload in [
        r#"{"scopes":[]}"#,
        r#"{"scopes":["whatsapp:unknown"]}"#,
        r#"{"scopes":["whatsapp:read","whatsapp:read"]}"#,
        "not json",
    ] {
        let (status, body) = call(&h.app, authed(req("POST", "/devices/a/api-key", payload))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "INVALID_DEVICE_API_SCOPES", "{payload}");
    }
    let (status, body) = call(
        &h.app,
        authed(req(
            "POST",
            "/devices/nope/api-key",
            r#"{"scopes":["whatsapp:read"]}"#,
        )),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "DEVICE_NOT_FOUND");
    for (method, path) in [
        ("POST", "/devices/a/api-key/rotate"),
        ("DELETE", "/devices/a/api-key"),
    ] {
        let (status, body) = call(&h.app, authed(req(method, path, ""))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {path}");
        assert_eq!(body["code"], "DEVICE_API_KEY_CONFLICT", "{method} {path}");
    }

    // 3. Issue a key with `whatsapp:read` on `a`.
    let (status, issued) = call(
        &h.app,
        authed(req(
            "POST",
            "/devices/a/api-key",
            r#"{"scopes":["whatsapp:read"]}"#,
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let key1 = issued["results"]["api_key"].as_str().unwrap().to_owned();
    assert!(key1.starts_with("gowa_dev_"));
    assert_eq!(issued["results"]["device_id"], "a");
    assert_eq!(
        issued["results"]["scopes"],
        serde_json::json!(["whatsapp:read"])
    );

    // Duplicate generation is a 409 conflict.
    let (status, body) = call(
        &h.app,
        authed(req(
            "POST",
            "/devices/a/api-key",
            r#"{"scopes":["whatsapp:read"]}"#,
        )),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_API_KEY_CONFLICT");

    // 4. `GET /devices?include_api_key_scopes=true` exposes only scopes, never the key.
    let (_, list_plain) = call(&h.app, authed(get("/devices"))).await;
    assert!(
        list_plain["results"]["data"][0]
            .get("api_key_scopes")
            .is_none()
    );
    let (_, list_scopes) = call(&h.app, authed(get("/devices?include_api_key_scopes=true"))).await;
    assert_eq!(
        list_scopes["results"]["data"][0]["api_key_scopes"],
        serde_json::json!(["whatsapp:read"])
    );
    assert!(
        list_scopes["results"]["data"][1]
            .get("api_key_scopes")
            .is_none()
    );
    assert!(!list_scopes.to_string().contains(&key1));

    // 5. Scope & device isolation checks.
    // Allowed with `whatsapp:read` on own device `a`.
    let (status, _) = call(&h.app, bearer(get("/devices/a/status"), &key1)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&h.app, bearer(get("/chats"), &key1)).await;
    assert_eq!(status, StatusCode::OK);

    // Admin-only routes are denied to Device API keys.
    for (method, path) in [
        ("GET", "/app/info"),
        ("GET", "/devices"),
        ("DELETE", "/devices/a"),
        ("POST", "/devices/a/api-key/rotate"),
    ] {
        let (status, body) = call(&h.app, bearer(req(method, path, ""), &key1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(body["code"], "ACCESS_DENIED", "{method} {path}");
    }

    // Missing scopes on own device `a` -> 403 ACCESS_DENIED.
    for (method, path, payload) in [
        ("POST", "/send/message", r#"{"phone":"1","message":"hi"}"#),
        ("POST", "/send/interactive-reply", "{}"),
        (
            "POST",
            "/user/my/privacy",
            r#"{"setting":"last_seen","value":"none"}"#,
        ),
        ("POST", "/devices/a/logout", ""),
        ("POST", "/chat/1@s.whatsapp.net/delete", ""),
    ] {
        let (status, body) = call(&h.app, bearer(req(method, path, payload), &key1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(body["code"], "ACCESS_DENIED", "{method} {path}");
    }

    // Cross-device access from `a`'s key to `b` -> 403 ACCESS_DENIED.
    let (status, body) = call(&h.app, bearer(get("/devices/b/status"), &key1)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");
    let mut cross_chats = bearer(get("/chats"), &key1);
    cross_chats
        .headers_mut()
        .insert("x-device-id", "b".parse().unwrap());
    let (status, body) = call(&h.app, cross_chats).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");

    // Basic Auth loses access to protected slot `a`, keeps access to unprotected slot `b`.
    let (status, body) = call(&h.app, authed(get("/devices/a/status"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");
    let mut admin_a_chats = authed(get("/chats"));
    admin_a_chats
        .headers_mut()
        .insert("x-device-id", "a".parse().unwrap());
    let (status, body) = call(&h.app, admin_a_chats).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");
    let (status, _) = call(&h.app, authed(get("/devices/b/status"))).await;
    assert_eq!(status, StatusCode::OK);

    // 6. Signed `/statics` enforcement while any Device API key is active.
    let (status, body) = call(&h.app, authed(get("/statics/qrcode/probe.png"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");
    let (status, body) = call(&h.app, bearer(get("/statics/qrcode/probe.png"), &key1)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");

    let dev_a = h.devices.get("a").await.unwrap();
    let dev_b = h.devices.get("b").await.unwrap();
    let sig_b_qr = ruwa_gateway::http::scopes::sign_static_path(
        h.devices.static_secret(),
        "/statics/qrcode/probe.png",
        "b",
        &dev_b.api_key_hash(),
        "",
    );
    let url_b_qr = format!("/statics/qrcode/probe.png?device_id=b&sig={sig_b_qr}");
    let (status, body) = raw(&h.app, authed(get(&url_b_qr))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "png");
    let (status, body) = call(&h.app, bearer(get(&url_b_qr), &key1)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");

    // `a` signed media works with `whatsapp:read`, but QR requires `whatsapp:session`.
    let sig_a_media = ruwa_gateway::http::scopes::sign_static_path(
        h.devices.static_secret(),
        "/statics/media/doc.txt",
        "a",
        &dev_a.api_key_hash(),
        "",
    );
    let url_a_media = format!("/statics/media/doc.txt?device_id=a&sig={sig_a_media}");
    let (status, body) = raw(&h.app, bearer(get(&url_a_media), &key1)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "hello");
    let sig_a_qr_old = ruwa_gateway::http::scopes::sign_static_path(
        h.devices.static_secret(),
        "/statics/qrcode/probe.png",
        "a",
        &dev_a.api_key_hash(),
        "",
    );
    let url_a_qr_old = format!("/statics/qrcode/probe.png?device_id=a&sig={sig_a_qr_old}");
    let (status, body) = call(&h.app, bearer(get(&url_a_qr_old), &key1)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");

    // 7. Rotate: `{}` and `null` are 400; empty body keeps scopes; replacing scopes updates them.
    for bad in ["{}", "null"] {
        let (status, body) = call(
            &h.app,
            authed(req("POST", "/devices/a/api-key/rotate", bad)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["code"], "INVALID_DEVICE_API_SCOPES", "{bad}");
    }
    let (status, rotated) = call(
        &h.app,
        authed(req(
            "POST",
            "/devices/a/api-key/rotate",
            r#"{"scopes":["whatsapp:read","whatsapp:session"]}"#,
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let key2 = rotated["results"]["api_key"].as_str().unwrap().to_owned();
    assert_ne!(key1, key2);

    // Old key is 401 immediately; old static signature is rejected even with the new key.
    let (status, _) = raw(&h.app, bearer(get("/devices/a/status"), &key1)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = call(&h.app, bearer(get(&url_a_qr_old), &key2)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "ACCESS_DENIED");

    // New signature works with `whatsapp:session`.
    let sig_a_qr_new = ruwa_gateway::http::scopes::sign_static_path(
        h.devices.static_secret(),
        "/statics/qrcode/probe.png",
        "a",
        &dev_a.api_key_hash(),
        "",
    );
    let url_a_qr_new = format!("/statics/qrcode/probe.png?device_id=a&sig={sig_a_qr_new}");
    let (status, body) = raw(&h.app, bearer(get(&url_a_qr_new), &key2)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "png");

    // Empty body on rotate preserves scopes.
    let (status, kept) = call(&h.app, authed(req("POST", "/devices/a/api-key/rotate", ""))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        kept["results"]["scopes"],
        serde_json::json!(["whatsapp:read", "whatsapp:session"])
    );

    // 8. Revoke restores Basic Auth and bare `/statics`.
    let (status, _) = call(&h.app, authed(req("DELETE", "/devices/a/api-key", ""))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&h.app, authed(get("/devices/a/status"))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = raw(&h.app, authed(get("/statics/qrcode/probe.png"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "png");
}

#[tokio::test]
async fn v10_10_and_v10_11_user_and_send_contracts() {
    let h = harness().await;

    // `/app/info` advertises `ws_events` and `video_note`.
    let (status, info) = call(&h.app, get("/app/info")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(info["results"]["ws_events"], true);
    assert_eq!(info["results"]["video_note"], true);

    // `POST /user/my/privacy` validates setting/value pairs before login.
    for payload in [
        r#"{}"#,
        r#"{"setting":"unknown","value":"all"}"#,
        r#"{"setting":"last_seen","value":"bogus"}"#,
        r#"{"setting":"online","value":"contacts"}"#,
    ] {
        let (status, body) = call(&h.app, post_json("/user/my/privacy", payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{payload}");
    }
    let (status, body) = call(
        &h.app,
        post_json(
            "/user/my/privacy",
            r#"{"setting":"last_seen","value":"contacts"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // `GET /user/lid` requires `phone` then login.
    let (status, body) = call(&h.app, get("/user/lid")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    let (status, body) = call(&h.app, get("/user/lid?phone=628123456789")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // `POST /send/chat-presence` accepts `recording` and rejects unknown actions.
    let (status, body) = call(
        &h.app,
        post_json(
            "/send/chat-presence",
            r#"{"phone":"628123456789","action":"recording"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // `POST /send/video` validates `as_note` restrictions before login.
    for payload in [
        r#"{"phone":"628123456789","video_url":"https://x.y/v.mp4","as_note":true,"caption":"hi"}"#,
        r#"{"phone":"628123456789","video_url":"https://x.y/v.mp4","as_note":true,"view_once":true}"#,
        r#"{"phone":"628123456789","video_url":"https://x.y/v.mp4","as_note":true,"gif_playback":true}"#,
        r#"{"phone":"120363000@newsletter","video_url":"https://x.y/v.mp4","as_note":true}"#,
        r#"{"phone":"status@broadcast","video_url":"https://x.y/v.mp4","as_note":true}"#,
    ] {
        let (status, body) = call(&h.app, post_json("/send/video", payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{payload}");
    }
    let (status, body) = call(
        &h.app,
        post_json(
            "/send/video",
            r#"{"phone":"628123456789","video_url":"https://x.y/v.mp4","as_note":true}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // `POST /send/interactive-reply` validates all 4 kinds and aliases before login.
    for payload in [
        r#"{}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"invalid","title":"Sales"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"list","title":"Sales"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"native_flow","title":"Sales"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"native_flow","name":"single_select","title":"Sales"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"native_flow","name":"custom","params_json":"[]","title":"Sales"}"#,
    ] {
        let (status, body) = call(&h.app, post_json("/send/interactive-reply", payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{payload}");
    }
    for payload in [
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"list","selected_id":"2","title":"Sales","description":"Quotes"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"button","selected_id":"yes","title":"Yes"}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"template_button","selected_id":"stop","title":"Stop","index":0}"#,
        r#"{"phone":"628123456789","reply_message_id":"m1","kind":"native_flow","name":"single_select","selected_id":"row-1","title":"Sales"}"#,
    ] {
        let (status, body) = call(&h.app, post_json("/send/interactive-reply", payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{payload}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{payload}");
    }

    // `POST /send/location` accepts optional `name` and `address`.
    let (status, body) = call(
        &h.app,
        post_json(
            "/send/location",
            r#"{"phone":"628123456789","latitude":"-7.797068","longitude":"110.370529","name":"Tugu Yogyakarta","address":"Jl. Jend. Sudirman"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // `POST /group/participants` validates `send_invite` and `invite_caption` rules.
    let (status, body) = call(
        &h.app,
        post_json(
            "/group/participants",
            r#"{"group_id":"120363000@g.us","participants":["628123456789"],"invite_caption":"Join us"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    let (status, body) = call(
        &h.app,
        post_json(
            "/group/participants/remove",
            r#"{"group_id":"120363000@g.us","participants":["628123456789"],"send_invite":true}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
    let (status, body) = call(
        &h.app,
        post_json(
            "/group/participants",
            r#"{"group_id":"120363000@g.us","participants":["628123456789"],"send_invite":true,"invite_caption":"Join us"}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_READY");

    // GOWA v10.12.0: `group_status` flag in `/app/info`, `as_group_status` validation on send & revoke.
    let (status, info) = call(&h.app, get("/app/info")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(info["results"]["group_status"], true);

    for (path, payload) in [
        (
            "/send/message",
            r#"{"phone":"628123456789","message":"hi","as_group_status":true}"#,
        ),
        (
            "/send/message",
            r#"{"phone":"120363000@g.us","message":"hi","as_group_status":true,"duration":86400}"#,
        ),
        (
            "/send/message",
            r#"{"phone":"120363000@g.us","message":"hi","as_group_status":true,"reply_message_id":"m1"}"#,
        ),
        (
            "/send/image",
            r#"{"phone":"120363000@g.us","image_url":"https://x.y/a.jpg","as_group_status":true,"view_once":true}"#,
        ),
        (
            "/send/video",
            r#"{"phone":"120363000@g.us","video_url":"https://x.y/v.mp4","as_group_status":true,"as_note":true}"#,
        ),
        (
            "/message/m1/revoke",
            r#"{"phone":"628123456789","as_group_status":true}"#,
        ),
    ] {
        let (status, body) = call(&h.app, post_json(path, payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {payload}");
        assert_eq!(body["code"], "VALIDATION_ERROR", "{path} {payload}");
    }
    for (path, payload) in [
        (
            "/send/message",
            r##"{"phone":"120363000@g.us","message":"hi","as_group_status":true,"allow_reshare":true,"background_color":"#112233","text_color":"#ffffff","font":"FB_SCRIPT"}"##,
        ),
        (
            "/send/image",
            r#"{"phone":"120363000@g.us","image_url":"https://x.y/a.jpg","as_group_status":true,"allow_reshare":true}"#,
        ),
        (
            "/send/video",
            r#"{"phone":"120363000@g.us","video_url":"https://x.y/v.mp4","as_group_status":true,"allow_reshare":true}"#,
        ),
        (
            "/message/m1/revoke",
            r#"{"phone":"120363000@g.us","as_group_status":true}"#,
        ),
    ] {
        let (status, body) = call(&h.app, post_json(path, payload)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path} {payload}");
        assert_eq!(body["code"], "DEVICE_NOT_READY", "{path} {payload}");
    }
}
