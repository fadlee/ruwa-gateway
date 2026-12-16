//! Contract tests for `ruwa waha` against `docs/upstream/waha/openapi.json`:
//! routes exist in the spec, HTTP responses and webhook bodies (golden
//! payloads per event) match its schemas.

use std::{path::Path, str::FromStr, sync::Arc, sync::LazyLock};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{
    auth::Auth,
    config::ApiKey,
    events::{self, ReceiptInfo},
    message::{self, Source},
    session::{self, IgnoreDefaults, Settings, Status, Waha},
};
use crate::{
    device::{DeviceManager, DeviceOptions, presence::PresenceOptions},
    events::IncomingMessage,
    storage::{Db, waha_session::WahaSessionStore},
    wa::{Jid, proto, sdk::protobuf::MessageField},
    webhook::Dispatcher,
};

static SPEC: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../docs/upstream/waha/openapi.json")).unwrap()
});

fn schema(name: &str) -> Value {
    SPEC["components"]["schemas"][name].clone()
}

/// A small OpenAPI schema check: `$ref`, required keys, primitive types,
/// enums, arrays, and `oneOf`/`anyOf`/`allOf`. `null` is accepted for any
/// property (WAHA itself sends `null` for many non-nullable ones).
fn check(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        let name = r.trim_start_matches("#/components/schemas/");
        return check(&SPEC["components"]["schemas"][name], value, path, errors);
    }
    if value.is_null() {
        return;
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(options) = schema.get(key).and_then(Value::as_array) {
            let ok = options.iter().any(|o| {
                let mut e = Vec::new();
                check(o, value, path, &mut e);
                e.is_empty()
            });
            if !ok {
                errors.push(format!("{path}: matches no {key} option"));
            }
            return;
        }
    }
    if let Some(all) = schema.get("allOf").and_then(Value::as_array) {
        for s in all {
            check(s, value, path, errors);
        }
    }
    // The spec types some string enums as `object`: the enum decides.
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            errors.push(format!("{path}: {value} not in enum"));
        }
        return;
    }
    let ty = schema.get("type").and_then(Value::as_str);
    let ok = match ty {
        // Free-form `items: {type: object}` lists hold strings (event names).
        Some("object") => {
            value.is_object() || (value.is_string() && schema.get("properties").is_none())
        }
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("number") | Some("integer") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        _ => true,
    };
    if !ok {
        errors.push(format!(
            "{path}: expected {}, got {value}",
            ty.unwrap_or("?")
        ));
        return;
    }
    if let Some(obj) = value.as_object() {
        for key in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !obj.contains_key(key) {
                errors.push(format!("{path}: missing required `{key}`"));
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (key, sub) in props {
                if let Some(v) = obj.get(key) {
                    check(sub, v, &format!("{path}.{key}"), errors);
                }
            }
        }
    }
    if let (Some(items), Some(list)) = (schema.get("items"), value.as_array()) {
        for (i, v) in list.iter().enumerate() {
            check(items, v, &format!("{path}[{i}]"), errors);
        }
    }
}

#[track_caller]
fn assert_schema(name: &str, value: &Value) {
    let s = schema(name);
    assert!(!s.is_null(), "schema {name} not in spec");
    let mut errors = Vec::new();
    check(&s, value, name, &mut errors);
    assert!(errors.is_empty(), "{name}: {errors:#?}\n{value:#}");
}

// ---------------------------------------------------------------- webhooks

fn own(pn: &str) -> events::Me {
    events::Me {
        pn: Some(pn.into()),
        lid: None,
    }
}

fn incoming(chat: &str, sender: &str, from_me: bool, message: proto::Message) -> IncomingMessage {
    IncomingMessage {
        id: "3EB0AAAA".into(),
        chat: Jid::from_str(chat).unwrap(),
        sender: Jid::from_str(sender).unwrap(),
        is_from_me: from_me,
        push_name: "Alice".into(),
        timestamp: 1_700_000_000,
        verified_name: None,
        verified_level: None,
        is_business: false,
        sender_alt: None,
        admin_revoke: false,
        message: Arc::new(message),
    }
}

fn text(t: &str) -> proto::Message {
    let mut m = proto::Message::default();
    m.conversation = Some(t.into());
    m
}

fn me() -> Option<Value> {
    Some(json!({"id": "999@c.us", "jid": "999:5@s.whatsapp.net", "pushName": "Me"}))
}

fn env(event: &str, payload: Value) -> Value {
    session::envelope(
        "default",
        Some(json!({"user.id": "1"})),
        me(),
        event,
        payload,
        None,
    )
}

#[test]
fn envelope_shape() {
    let e = env("message", json!({}));
    assert!(e["id"].as_str().unwrap().starts_with("evt_"));
    assert_eq!(e["id"].as_str().unwrap().len(), 30);
    assert_eq!(e["id"], e["id"].as_str().unwrap().to_lowercase());
    assert_eq!(e["engine"], "GOWS");
    assert_eq!(e["session"], "default");
    assert_eq!(e["metadata"]["user.id"], "1");
    assert_eq!(e["environment"]["version"], super::WAHA_VERSION);
    let no_meta = session::envelope("s", None, None, "message", json!({}), None);
    assert!(no_meta.get("metadata").is_none());
    assert!(no_meta["me"].is_null());
}

#[test]
fn golden_session_status() {
    let payload = session::status_payload(
        "default",
        Status::Working,
        &[
            (Status::Starting, 1),
            (Status::ScanQrCode, 2),
            (Status::Working, 3),
        ],
        None,
    );
    assert_eq!(
        payload,
        json!({
            "name": "default",
            "status": "WORKING",
            "statuses": [
                {"status": "STARTING", "timestamp": 1},
                {"status": "SCAN_QR_CODE", "timestamp": 2},
                {"status": "WORKING", "timestamp": 3},
            ],
            "data": null,
        })
    );
    assert_schema("WASessionStatusBody", &payload);
    assert_schema("WAHAWebhookSessionStatus", &env("session.status", payload));
}

#[test]
fn golden_message_and_message_any() {
    let direct = incoming(
        "111@s.whatsapp.net",
        "111@s.whatsapp.net",
        false,
        text("hi"),
    );
    let payload = Value::Object(message::wa_message(&direct, Source::App));
    assert_schema("WAMessage", &payload);
    assert_schema("WAHAWebhookMessage", &env("message", payload.clone()));
    assert_schema("WAHAWebhookMessageAny", &env("message.any", payload));

    let group = incoming("123-456@g.us", "999:5@s.whatsapp.net", true, text("yo"));
    let payload = Value::Object(message::wa_message(&group, Source::Api));
    assert_eq!(payload["id"], "true_123-456@g.us_3EB0AAAA_999@c.us");
    assert_eq!(payload["participant"], "999@c.us");
    assert_eq!(payload["source"], "api");
    assert_schema("WAHAWebhookMessageAny", &env("message.any", payload));

    // Location + vCard + reply.
    let mut m = proto::Message::default();
    let mut loc = proto::message::LocationMessage::default();
    loc.degrees_latitude = Some(-6.2);
    loc.degrees_longitude = Some(106.8);
    loc.name = Some("Monas".into());
    let mut ci = proto::ContextInfo::default();
    ci.stanza_id = Some("QUOTED".into());
    ci.participant = Some("222@s.whatsapp.net".into());
    ci.quoted_message = MessageField::some(text("original"));
    loc.context_info = MessageField::some(ci);
    m.location_message = MessageField::some(loc);
    let payload = Value::Object(message::wa_message(
        &incoming("111@s.whatsapp.net", "111@s.whatsapp.net", false, m),
        Source::App,
    ));
    assert_eq!(payload["location"]["latitude"], "-6.2");
    assert_eq!(payload["location"]["name"], "Monas");
    assert_eq!(payload["replyTo"]["id"], "QUOTED");
    assert_eq!(payload["replyTo"]["participant"], "222@c.us");
    assert_eq!(payload["replyTo"]["body"], "original");
    assert_schema("WAHAWebhookMessage", &env("message", payload));
}

#[test]
fn golden_reaction_revoked_edited() {
    let mut m = proto::Message::default();
    let mut r = proto::message::ReactionMessage::default();
    r.text = Some("👍".into());
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some("111@s.whatsapp.net".into());
    key.from_me = Some(true);
    key.id = Some("TARGET".into());
    r.key = MessageField::some(key.clone());
    m.reaction_message = MessageField::some(r);
    let reaction = incoming("111@s.whatsapp.net", "111@s.whatsapp.net", false, m);
    let out = events::derived_events(&reaction, Source::App, &own("999@s.whatsapp.net"));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, "message.reaction");
    assert_eq!(out[0].1["reaction"]["text"], "👍");
    assert_eq!(out[0].1["reaction"]["messageId"], "true_111@c.us_TARGET");
    assert!(!message::is_regular(&reaction.message));

    // Seen on a real account: the reactor writes the key from its side
    // (our LID, fromMe=false) for a message we sent in this chat.
    let mut m = proto::Message::default();
    let mut r = proto::message::ReactionMessage::default();
    r.text = Some("👍".into());
    let mut theirs = proto::MessageKey::default();
    theirs.remote_jid = Some("198092649443583@lid".into());
    theirs.from_me = Some(false);
    theirs.id = Some("3EB06F".into());
    r.key = MessageField::some(theirs);
    m.reaction_message = MessageField::some(r);
    let reaction = incoming("179036449935529@lid", "179036449935529@lid", false, m);
    let out = events::derived_events(&reaction, Source::App, &own("6281@s.whatsapp.net"));
    assert_eq!(
        out[0].1["reaction"]["messageId"],
        "true_179036449935529@lid_3EB06F"
    );

    // Same in a group: the key names us (by LID) as the participant.
    let mut m = proto::Message::default();
    let mut r = proto::message::ReactionMessage::default();
    r.text = Some("👍".into());
    let mut theirs = proto::MessageKey::default();
    theirs.remote_jid = Some("1203@g.us".into());
    theirs.from_me = Some(false);
    theirs.participant = Some("198092649443583@lid".into());
    theirs.id = Some("3EB0CB".into());
    r.key = MessageField::some(theirs);
    m.reaction_message = MessageField::some(r);
    let reaction = incoming("1203@g.us", "179036449935529@lid", false, m);
    let mut own = own("6281@s.whatsapp.net");
    own.lid = Some("198092649443583@lid".into());
    let out = events::derived_events(&reaction, Source::App, &own);
    assert_eq!(
        out[0].1["reaction"]["messageId"],
        "true_1203@g.us_3EB0CB_6281@c.us"
    );
    assert_schema("WAMessageReaction", &out[0].1);
    assert_schema(
        "WAHAWebhookMessageReaction",
        &env("message.reaction", out[0].1.clone()),
    );

    let mut m = proto::Message::default();
    let mut pm = proto::message::ProtocolMessage::default();
    pm.r#type = Some(proto::message::protocol_message::Type::Revoke);
    pm.key = MessageField::some(key.clone());
    m.protocol_message = MessageField::some(pm);
    let revoke = incoming("111@s.whatsapp.net", "111@s.whatsapp.net", false, m);
    let out = events::derived_events(&revoke, Source::App, &Default::default());
    assert_eq!(out[0].0, "message.revoked");
    assert_eq!(out[0].1["revokedMessageId"], "TARGET");
    assert!(out[0].1["before"].is_null());
    assert_schema("WAMessageRevokedBody", &out[0].1);
    assert_schema(
        "WAHAWebhookMessageRevoked",
        &env("message.revoked", out[0].1.clone()),
    );

    let mut m = proto::Message::default();
    let mut pm = proto::message::ProtocolMessage::default();
    pm.r#type = Some(proto::message::protocol_message::Type::MessageEdit);
    pm.key = MessageField::some(key);
    pm.edited_message = MessageField::some(text("fixed"));
    m.protocol_message = MessageField::some(pm);
    let edit = incoming("111@s.whatsapp.net", "111@s.whatsapp.net", false, m);
    let out = events::derived_events(&edit, Source::App, &Default::default());
    assert_eq!(out[0].0, "message.edited");
    assert_eq!(out[0].1["body"], "fixed");
    assert_eq!(out[0].1["editedMessageId"], "TARGET");
    assert_schema("WAMessageEditedBody", &out[0].1);
    assert_schema(
        "WAHAWebhookMessageEdited",
        &env("message.edited", out[0].1.clone()),
    );
}

#[test]
fn golden_message_ack() {
    let receipt = ReceiptInfo {
        chat: "111@s.whatsapp.net".into(),
        sender: "111@s.whatsapp.net".into(),
        is_from_me: false,
        is_group: false,
        message_ids: vec!["A1".into(), "A2".into()],
        kind: "read".into(),
        timestamp: 1_700_000_000,
    };
    let out = events::ack_payloads(&receipt, "999@s.whatsapp.net");
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, "message.ack");
    assert_eq!(out[0].1["id"], "true_111@c.us_A1");
    assert_eq!(out[0].1["ack"], 3);
    assert_eq!(out[0].1["ackName"], "READ");
    assert_eq!(out[0].1["fromMe"], true);
    assert_schema("WAMessageAckBody", &out[0].1);
    assert_schema(
        "WAHAWebhookMessageAck",
        &env("message.ack", out[0].1.clone()),
    );

    let group = ReceiptInfo {
        chat: "123-456@g.us".into(),
        sender: "222@s.whatsapp.net".into(),
        is_group: true,
        kind: "delivery".into(),
        message_ids: vec!["G1".into()],
        ..receipt.clone()
    };
    let out = events::ack_payloads(&group, "999@s.whatsapp.net");
    assert_eq!(out[0].0, "message.ack.group");
    assert_eq!(out[0].1["id"], "true_123-456@g.us_G1_999@c.us");
    assert_eq!(out[0].1["participant"], "222@c.us");
    assert_eq!(out[0].1["ackName"], "DEVICE");
    assert_schema(
        "WAHAWebhookMessageAckGroup",
        &env("message.ack.group", out[0].1.clone()),
    );

    for (kind, want) in [
        ("played", Some(4)),
        ("server-error", Some(-1)),
        ("sender", None),
        ("retry", None),
    ] {
        assert_eq!(events::ack_for_receipt(kind), want, "{kind}");
    }
}

// -------------------------------------------------------------------- HTTP

/// Every route `ruwa waha` serves (except `/api/files`, which WAHA serves
/// as static files) exists in the spec with the same method.
#[test]
fn routes_exist_in_spec() {
    let routes = [
        ("get", "/ping"),
        ("get", "/health"),
        ("get", "/api/version"),
        ("get", "/api/server/version"),
        ("get", "/api/sessions"),
        ("post", "/api/sessions"),
        ("post", "/api/sessions/start"),
        ("post", "/api/sessions/stop"),
        ("post", "/api/sessions/logout"),
        ("get", "/api/sessions/{session}"),
        ("put", "/api/sessions/{session}"),
        ("delete", "/api/sessions/{session}"),
        ("get", "/api/sessions/{session}/me"),
        ("post", "/api/sessions/{session}/start"),
        ("post", "/api/sessions/{session}/stop"),
        ("post", "/api/sessions/{session}/logout"),
        ("post", "/api/sessions/{session}/restart"),
        ("get", "/api/{session}/auth/qr"),
        ("post", "/api/{session}/auth/request-code"),
        ("post", "/api/sendText"),
        ("get", "/api/sendText"),
        ("post", "/api/sendImage"),
        ("post", "/api/sendFile"),
        ("post", "/api/sendVoice"),
        ("post", "/api/sendVideo"),
        ("post", "/api/sendLocation"),
        ("post", "/api/sendContactVcard"),
        ("post", "/api/sendPoll"),
        ("post", "/api/sendSeen"),
        ("post", "/api/startTyping"),
        ("post", "/api/stopTyping"),
        ("put", "/api/reaction"),
        ("get", "/api/contacts/check-exists"),
        ("get", "/api/checkNumberStatus"),
    ];
    for (method, path) in routes {
        assert!(
            SPEC["paths"][path].get(method).is_some(),
            "{method} {path} not in openapi.json"
        );
    }
}

struct Harness {
    app: Router,
    waha: Arc<Waha>,
    _dir: tempfile::TempDir,
}

async fn harness(key: ApiKey) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::open(&root.join("ruwa.db").to_string_lossy()).unwrap();
    let devices = DeviceManager::bootstrap(
        DeviceOptions {
            root: root.join("devices"),
            qr_dir: root.join("qr"),
            os: "Chrome".into(),
            media_dir: root.join("media"),
            auto_download_media: false,
            ignore_status_media: false,
            all_device_receipts: true,
            auto_reject_call: false,
            auto_mark_read: false,
            auto_reply: String::new(),
            presence: PresenceOptions::default(),
            proxy: None,
            include_outgoing: true,
            create_default: false,
            restore_paired: false,
        },
        db.clone(),
        Dispatcher::disabled().unwrap(),
        None,
    )
    .await
    .unwrap();
    let waha = Waha::load(
        devices,
        WahaSessionStore::new(db),
        Settings {
            base_url: "http://localhost:3000".into(),
            files_dir: root.join("files"),
            files_lifetime: None,
            download_media: true,
            global_webhook: None,
            ignore: IgnoreDefaults::default(),
            worker_id: None,
        },
    )
    .await
    .unwrap();
    let app = super::routes::router(
        waha.clone(),
        Auth {
            key,
            excluded: vec![],
        },
    );
    Harness {
        app,
        waha,
        _dir: dir,
    }
}

async fn open() -> Harness {
    harness(ApiKey::None).await
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    call_with(app, method, uri, body, &[]).await
}

async fn call_with(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

#[tokio::test]
async fn ping_health_version() {
    let h = harness(ApiKey::Plain("secret".into())).await;
    assert_eq!(
        call(&h.app, "GET", "/ping", None).await,
        (StatusCode::OK, json!({"message": "pong"}))
    );
    // `/health` and `/api/*` need the key.
    let (status, body) = call(&h.app, "GET", "/health", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"message": "Unauthorized", "statusCode": 401}));
    let (status, body) =
        call_with(&h.app, "GET", "/health", None, &[("X-Api-Key", "secret")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let (status, body) = call(&h.app, "GET", "/api/version?x-api-key=secret", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_schema("WAHAEnvironment", &body);
    let (status, _) = call_with(
        &h.app,
        "GET",
        "/api/server/version",
        None,
        &[("X-Api-Key", "nope")],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sessions_crud() {
    let h = open().await;
    let config = json!({
        "metadata": {"user.id": "42"},
        "webhooks": [{"url": "http://127.0.0.1:9/hook", "events": ["message", "session.status"]}],
    });
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "s1", "start": false, "config": config})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_schema("SessionDTO", &body);
    assert_eq!(
        body,
        json!({"name": "s1", "status": "STOPPED", "config": config})
    );

    // The config is stored for the next run.
    let stored = h.waha.store.get("s1").await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stored.config).unwrap(),
        config
    );

    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "s1", "start": false})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        json!({
            "statusCode": 422,
            "message": "Session 's1' already exists. Use PUT to update it.",
            "error": "Unprocessable Entity",
        })
    );

    // Only running sessions without `all`.
    assert_eq!(
        call(&h.app, "GET", "/api/sessions", None).await.1,
        json!([])
    );
    let (_, list) = call(&h.app, "GET", "/api/sessions?all=true", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_schema("SessionInfo", &list[0]);
    assert_eq!(list[0]["status"], "STOPPED");
    assert!(list[0]["me"].is_null());

    let (status, info) = call(&h.app, "GET", "/api/sessions/s1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_schema("SessionInfo", &info);
    assert_eq!(info["config"], config);

    let (status, body) = call(&h.app, "GET", "/api/sessions/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        json!({"statusCode": 404, "message": "Session not found", "error": "Not Found"})
    );

    let new_config = json!({"metadata": {"user.id": "43"}});
    let (status, body) = call(
        &h.app,
        "PUT",
        "/api/sessions/s1",
        Some(json!({"config": new_config})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["config"], new_config);
    assert_eq!(
        h.waha.get("s1").await.unwrap().metadata(),
        Some(json!({"user.id": "43"}))
    );

    let (status, body) = call(&h.app, "GET", "/api/sessions/s1/me", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_null());

    let (status, body) = call(&h.app, "POST", "/api/sessions/s1/stop", None).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["status"], "STOPPED");
    assert_eq!(
        h.waha.store.get("s1").await.unwrap().unwrap().autostart,
        Some(false)
    );

    assert_eq!(
        call(&h.app, "DELETE", "/api/sessions/s1", None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&h.app, "GET", "/api/sessions/s1", None).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(h.waha.store.get("s1").await.unwrap().is_none());
    // Idempotent.
    assert_eq!(
        call(&h.app, "DELETE", "/api/sessions/s1", None).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn session_name_defaults_and_bad_config() {
    let h = open().await;
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"start": false})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let name = body["name"].as_str().unwrap();
    assert!(name.starts_with("session_") && name.len() == 34, "{name}");
    assert_eq!(body["config"], Value::Null);

    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "bad", "start": false, "config": {"webhooks": "x"}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["statusCode"], 400);
    assert!(h.waha.get("bad").await.is_none());

    let (status, body) = call_with(
        &h.app,
        "POST",
        "/api/sessions",
        None,
        &[("content-type", "application/json")],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn sending_needs_a_working_session() {
    let h = open().await;
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sendText",
        Some(json!({"chatId": "111@c.us", "text": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        json!({"error": "Session \"default\" does not exist", "session": "default"})
    );

    let (status, body) = call(&h.app, "POST", "/api/sendText", Some(json!({"text": "hi"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!(["chatId should not be empty"]));

    let (status, body) = call(
        &h.app,
        "PUT",
        "/api/reaction",
        Some(json!({"messageId": "AAA", "reaction": "👍"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], super::ids::MESSAGE_ID_FORMAT_ERROR);

    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sendSeen",
        Some(json!({"chatId": "111@c.us", "type": "played"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test(start_paused = true)]
async fn not_working_session_is_422_after_waiting() {
    let h = open().await;
    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "default", "start": false})),
    )
    .await;
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sendText",
        Some(json!({"chatId": "111@c.us", "text": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        json!({
            "error": "Session status is not as expected. Try again later or restart the session",
            "session": "default",
            "status": "STOPPED",
            "expected": ["WORKING"],
        })
    );
    let (status, body) = call(&h.app, "GET", "/api/default/auth/qr", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["expected"], json!(["SCAN_QR_CODE"]));
}

#[tokio::test]
async fn files_and_unknown_routes() {
    let h = open().await;
    let dir = h.waha.settings.files_dir.join("default");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("false_1@c.us_A.jpeg"), b"jpg").unwrap();
    let res = h
        .app
        .clone()
        .oneshot(
            Request::get("/api/files/default/false_1@c.us_A.jpeg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/jpeg");
    assert_eq!(
        call(&h.app, "GET", "/api/files/default/missing.jpeg", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = call(&h.app, "GET", "/api/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Cannot GET /api/nope");
    assert!(Path::new(&h.waha.settings.files_dir).exists());
}
