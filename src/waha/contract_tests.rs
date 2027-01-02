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
    groups,
    message::{self, Source},
    polls,
    session::{self, IgnoreDefaults, Settings, Status, Waha},
};
use crate::{
    device::{DeviceManager, DeviceOptions, presence::PresenceOptions},
    events::IncomingMessage,
    storage::{Db, waha_session::WahaSessionStore},
    wa::{
        Jid, proto,
        sdk::{
            GroupMetadata, GroupParticipant, ParticipantType,
            protobuf::MessageField,
            wacore::{
                Timestamp,
                stanza::groups::{GroupNotificationAction, GroupParticipantInfo},
                types::events::GroupUpdate,
            },
        },
    },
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
fn golden_presence_update() {
    use super::presence::{Entry, Kind, chat_json};
    let online = chat_json(
        "111@s.whatsapp.net",
        &[Entry {
            participant: "111@c.us".into(),
            kind: Kind::Online,
            last_seen: Some(1686568773),
        }],
    );
    assert_eq!(
        online,
        json!({
            "id": "111@c.us",
            "presences": [{"participant": "111@c.us", "lastKnownPresence": "online", "lastSeen": 1686568773}],
        })
    );
    assert_schema("WAHAChatPresences", &online);
    assert_schema("WAHAWebhookPresenceUpdate", &env("presence.update", online));
    let typing = chat_json(
        "1203@g.us",
        &[Entry {
            participant: "179@lid".into(),
            kind: Kind::Typing,
            last_seen: None,
        }],
    );
    assert_eq!(typing["presences"][0]["lastKnownPresence"], "typing");
    assert!(typing["presences"][0]["lastSeen"].is_null());
    assert_schema("WAHAWebhookPresenceUpdate", &env("presence.update", typing));
}

#[test]
fn golden_calls() {
    let call = events::CallInfo {
        id: "ABCDEF".into(),
        from: "179:3@lid".into(),
        group: None,
        timestamp: 1700000000,
        is_video: true,
        is_group: false,
    };
    let payload = events::call_payload(&call, json!({"from": "179:3@lid"}));
    assert_eq!(
        payload,
        json!({
            "id": "ABCDEF",
            "from": "179@lid",
            "timestamp": 1700000000,
            "isVideo": true,
            "isGroup": false,
            "_data": {"from": "179:3@lid"},
        })
    );
    assert_schema("CallData", &payload);
    for (event, schema) in [
        ("call.received", "WAHAWebhookCallReceived"),
        ("call.accepted", "WAHAWebhookCallAccepted"),
        ("call.rejected", "WAHAWebhookCallRejected"),
    ] {
        assert_schema(schema, &env(event, payload.clone()));
    }
}

fn poll_update(chat: &str, from_me: bool, participant: Option<&str>) -> proto::Message {
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(chat.into());
    key.from_me = Some(from_me);
    key.id = Some("POLL1".into());
    key.participant = participant.map(str::to_owned);
    let mut update = proto::message::PollUpdateMessage::default();
    update.poll_creation_message_key = MessageField::some(key);
    update.sender_timestamp_ms = Some(1_700_000_000_123);
    let mut m = proto::Message::default();
    m.poll_update_message = MessageField::some(update);
    m
}

#[test]
fn golden_poll_vote_group() {
    // Someone votes on our poll in a group: the creation key names us as
    // participant, so the poll id is our own.
    let msg = incoming(
        "120363000000000001@g.us",
        "111@s.whatsapp.net",
        false,
        poll_update("120363000000000001@g.us", false, Some("999@s.whatsapp.net")),
    );
    let me = own("999@s.whatsapp.net");
    let key = events::OurKey::new(
        msg.message
            .poll_update_message
            .poll_creation_message_key
            .as_option()
            .unwrap(),
        &me,
        "120363000000000001@g.us",
    );
    let vote = polls::Vote {
        message: &msg,
        poll: key,
        selected: Some(vec!["Yes".into()]),
        timestamp_ms: 1_700_000_000_123,
    };
    let payload = polls::vote_payload(&vote, &me);
    assert_eq!(
        payload["poll"],
        json!({
            "id": "true_120363000000000001@g.us_POLL1_999@c.us",
            "to": "120363000000000001@g.us",
            "from": "999@c.us",
            "fromMe": true,
        })
    );
    assert_eq!(
        payload["vote"],
        json!({
            "id": "false_120363000000000001@g.us_3EB0AAAA_111@c.us",
            "from": "120363000000000001@g.us",
            "fromMe": false,
            "to": "111@c.us",
            "participant": "111@c.us",
            "selectedOptions": ["Yes"],
            "timestamp": 1_700_000_000_123i64,
        })
    );
    assert_schema("PollVotePayload", &payload);
    assert_schema("WAHAWebhookPollVote", &env("poll.vote", payload.clone()));

    let failed = polls::Vote {
        selected: None,
        ..vote
    };
    let payload = polls::vote_payload(&failed, &me);
    assert_eq!(payload["vote"]["selectedOptions"], Value::Null);
}

#[test]
fn golden_poll_vote_direct() {
    // A contact votes on our poll in a direct chat: the key points at us
    // (their side), the poll is ours in their chat. GOWS leaves `to` empty.
    let msg = incoming(
        "111@s.whatsapp.net",
        "111@s.whatsapp.net",
        false,
        poll_update("999@s.whatsapp.net", false, None),
    );
    let me = own("999@s.whatsapp.net");
    let key = events::OurKey::new(
        msg.message
            .poll_update_message
            .poll_creation_message_key
            .as_option()
            .unwrap(),
        &me,
        "111@s.whatsapp.net",
    );
    let payload = polls::vote_payload(
        &polls::Vote {
            message: &msg,
            poll: key,
            selected: Some(vec![]),
            timestamp_ms: 1,
        },
        &me,
    );
    assert_eq!(
        payload["poll"],
        json!({"id": "true_111@c.us_POLL1", "to": "111@c.us", "from": "999@c.us", "fromMe": true})
    );
    assert_eq!(payload["vote"]["id"], "false_111@c.us_3EB0AAAA");
    assert_eq!(payload["vote"]["from"], "111@c.us");
    assert_eq!(payload["vote"]["to"], Value::Null);
    assert_eq!(payload["vote"]["selectedOptions"], json!([]));
}

#[test]
fn poll_creation_and_option_hashes() {
    let mut poll = proto::message::PollCreationMessage::default();
    poll.name = Some("Q".into());
    for name in ["Yes", "No"] {
        let mut o = proto::message::poll_creation_message::Option::default();
        o.option_name = Some(name.into());
        poll.options.push(o);
    }
    let mut m = proto::Message::default();
    m.poll_creation_message_v3 = MessageField::some(poll);
    assert!(polls::creation(&m).is_none(), "no secret, no poll");
    let mut info = proto::MessageContextInfo::default();
    info.message_secret = Some(vec![1; 32]);
    m.message_context_info = MessageField::some(info);
    let (options, secret) = polls::creation(&m).unwrap();
    assert_eq!(options, vec!["Yes", "No"]);
    assert_eq!(secret, vec![1; 32]);

    let options = vec!["Yes".to_owned(), "No".to_owned()];
    let no = crate::wa::sdk::wacore::poll::compute_option_hash("No")
        .as_slice()
        .to_vec();
    assert_eq!(polls::names_for(&options, &[no]), vec!["No"]);
    assert!(polls::names_for(&options, &[vec![0; 32]]).is_empty());
}

fn stored(chat: &str, sender: &str, from_me: bool) -> crate::storage::chat::Message {
    crate::storage::chat::Message {
        id: "3EB0BBBB".into(),
        chat_jid: chat.into(),
        device_id: "default".into(),
        sender: sender.into(),
        content: "hello".into(),
        timestamp: 1_700_000_000,
        is_from_me: from_me,
        media_type: String::new(),
        call_metadata: String::new(),
        filename: String::new(),
        url: String::new(),
        direct_path: String::new(),
        media_key: None,
        file_sha256: None,
        file_enc_sha256: None,
        file_length: 0,
        referral_metadata: String::new(),
        context_metadata: String::new(),
        created_at: 0,
        updated_at: 0,
    }
}

#[test]
fn stored_message_shapes() {
    let row = stored("111@s.whatsapp.net", "111@s.whatsapp.net", false);
    let m = Value::Object(message::stored_wa_message(
        &row,
        Some("999@s.whatsapp.net"),
        None,
    ));
    assert_eq!(m["id"], "false_111@c.us_3EB0BBBB");
    assert_eq!(m["from"], "111@c.us");
    assert_eq!(m["body"], "hello");
    assert_eq!(m["ack"], 2);
    assert_eq!(m["ackName"], "DEVICE");
    assert_eq!(m["hasMedia"], false);
    assert_eq!(m["source"], "app");
    assert_schema("WAMessage", &m);

    // Own message in a group, read by everyone, replying to someone.
    let mut row = stored("120363000000000001@g.us", "999@s.whatsapp.net", true);
    row.media_type = "image".into();
    row.context_metadata =
        r#"{"replied_to_id":"Q1","replied_to_sender":"111@s.whatsapp.net"}"#.into();
    let m = Value::Object(message::stored_wa_message(
        &row,
        Some("999@s.whatsapp.net"),
        Some(3),
    ));
    assert_eq!(m["id"], "true_120363000000000001@g.us_3EB0BBBB_999@c.us");
    assert_eq!(m["participant"], "999@c.us");
    assert_eq!(m["ack"], 3);
    assert_eq!(m["ackName"], "READ");
    assert_eq!(m["hasMedia"], true);
    assert_eq!(m["replyTo"]["id"], "Q1");
    assert_eq!(m["replyTo"]["participant"], "111@c.us");
    assert_schema("WAMessage", &m);

    // Own direct message: the id carries no participant.
    let row = stored("111@s.whatsapp.net", "999@s.whatsapp.net", true);
    let m = Value::Object(message::stored_wa_message(
        &row,
        Some("999@s.whatsapp.net"),
        None,
    ));
    assert_eq!(m["id"], "true_111@c.us_3EB0BBBB");
    assert_eq!(m["ackName"], "SERVER");
}

#[tokio::test]
async fn chats_validate_first() {
    let h = open().await;
    for (method, path) in [
        ("DELETE", "/api/default/chats/1@c.us"),
        ("DELETE", "/api/default/chats/1@c.us/messages"),
    ] {
        let (status, _) = call(&h.app, method, path, None).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{method} {path}");
    }
    for (method, path, body, message) in [
        (
            "GET",
            "/api/default/chats?sortBy=age",
            None,
            json!(["sortBy must be one of the following values: conversationTimestamp, id, name"]),
        ),
        (
            "GET",
            "/api/default/chats?sortOrder=up",
            None,
            json!(["sortOrder must be one of the following values: desc, asc"]),
        ),
        (
            "GET",
            "/api/default/chats?limit=x",
            None,
            json!(["limit must be a number conforming to the specified constraints"]),
        ),
        (
            "GET",
            "/api/default/chats/1@c.us/messages?filter.ack=SEEN",
            None,
            json!([
                "filter.ack must be one of the following values: ERROR, PENDING, SERVER, DEVICE, READ, PLAYED"
            ]),
        ),
        (
            "GET",
            "/api/default/chats/1@c.us/messages?downloadMedia=maybe",
            None,
            json!(["downloadMedia must be a boolean value"]),
        ),
        (
            "GET",
            "/api/messages?session=default",
            None,
            json!(["chatId should not be empty"]),
        ),
        (
            "POST",
            "/api/default/chats/overview",
            Some(json!({})),
            json!(["pagination should not be empty"]),
        ),
        (
            "PUT",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA",
            Some(json!({})),
            json!(["text should not be empty"]),
        ),
        (
            "POST",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA/pin",
            Some(json!({})),
            json!(["duration should not be empty"]),
        ),
        (
            "POST",
            "/api/sendPollVote",
            Some(json!({"chatId": "1@c.us"})),
            json!([
                "pollMessageId should not be empty",
                "votes should not be empty"
            ]),
        ),
    ] {
        let (status, got) = call(&h.app, method, path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {got}");
        assert_eq!(got["message"], message, "{method} {path}");
    }
    for (method, path, body) in [
        ("GET", "/api/default/chats", None),
        ("GET", "/api/default/chats/overview", None),
        (
            "POST",
            "/api/default/chats/overview",
            Some(json!({"pagination": {"limit": 1}})),
        ),
        ("GET", "/api/default/chats/1@c.us/picture", None),
        ("GET", "/api/default/chats/1@c.us/messages", None),
        ("GET", "/api/messages?chatId=1@c.us", None),
        ("POST", "/api/default/chats/1@c.us/messages/read", None),
        (
            "GET",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA",
            None,
        ),
        (
            "DELETE",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA",
            None,
        ),
        (
            "PUT",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA",
            Some(json!({"text": "x"})),
        ),
        (
            "POST",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA/pin",
            Some(json!({"duration": 86400})),
        ),
        (
            "POST",
            "/api/default/chats/1@c.us/messages/true_1@c.us_AAA/unpin",
            None,
        ),
        ("POST", "/api/default/chats/1@c.us/archive", None),
        ("POST", "/api/default/chats/1@c.us/unarchive", None),
        ("POST", "/api/default/chats/1@c.us/unread", None),
        (
            "POST",
            "/api/sendPollVote",
            Some(json!({"chatId": "1@c.us", "pollMessageId": "true_1@c.us_AAA", "votes": []})),
        ),
    ] {
        let (status, got) = call(&h.app, method, path, body).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {path}: {got}"
        );
    }
}

fn group_update(action: GroupNotificationAction, by: Option<&str>) -> GroupUpdate {
    GroupUpdate::builder()
        .group_jid(Jid::from_str("120363000000000001@g.us").unwrap())
        .timestamp(Timestamp::from_secs(1_700_000_000).unwrap())
        .addressing_mode(crate::wa::sdk::wacore::types::message::AddressingMode::Lid)
        .maybe_participant(by.map(|j| Jid::from_str(j).unwrap()))
        .action(Box::new(action))
        .build()
}

fn member(jid: &str, pn: Option<&str>) -> GroupParticipantInfo {
    GroupParticipantInfo::builder()
        .jid(Jid::from_str(jid).unwrap())
        .maybe_phone_number(pn.map(|j| Jid::from_str(j).unwrap()))
        .build()
}

fn group_events(update: &GroupUpdate) -> groups::Derived {
    let me = own("999@s.whatsapp.net");
    groups::derived(update, 1_700_000_000_000, |j| me.is(&j.to_string()))
}

#[test]
fn golden_group_v2_participants_and_leave() {
    let update = group_update(
        GroupNotificationAction::add()
            .participants(vec![member("179@lid", Some("111@s.whatsapp.net"))])
            .build(),
        None,
    );
    let d = group_events(&update);
    assert!(!d.joined);
    assert_eq!(d.events.len(), 1);
    let (event, payload) = &d.events[0];
    assert_eq!(*event, "group.v2.participants");
    assert_eq!(payload["type"], "join");
    assert_eq!(payload["group"], json!({"id": "120363000000000001@g.us"}));
    assert_eq!(
        payload["participants"],
        json!([{"id": "179@lid", "pn": "111@c.us", "role": "participant"}])
    );
    assert_schema("GroupV2ParticipantsEvent", payload);
    assert_schema("WebhookGroupV2Participants", &env(event, payload.clone()));

    // We were removed: participants (leave) and group.v2.leave.
    let update = group_update(
        GroupNotificationAction::remove()
            .participants(vec![member("999@s.whatsapp.net", None)])
            .build(),
        Some("111@s.whatsapp.net"),
    );
    let d = group_events(&update);
    let names: Vec<&str> = d.events.iter().map(|(e, _)| *e).collect();
    assert_eq!(names, ["group.v2.participants", "group.v2.leave"]);
    assert_eq!(d.events[0].1["participants"][0]["role"], "left");
    assert_eq!(d.events[0].1["participants"][0]["pn"], "999@c.us");
    assert_schema("GroupV2LeaveEvent", &d.events[1].1);
    assert_schema(
        "WebhookGroupV2Leave",
        &env("group.v2.leave", d.events[1].1.clone()),
    );

    for (action, kind, role) in [
        (
            GroupNotificationAction::promote()
                .participants(vec![member("179@lid", None)])
                .build(),
            "promote",
            "admin",
        ),
        (
            GroupNotificationAction::demote()
                .participants(vec![member("179@lid", None)])
                .build(),
            "demote",
            "participant",
        ),
    ] {
        let d = group_events(&group_update(action, None));
        assert_eq!(d.events[0].1["type"], kind);
        assert_eq!(d.events[0].1["participants"][0]["role"], role);
        assert_eq!(d.events[0].1["participants"][0]["pn"], Value::Null);
    }

    // We were added: the caller fetches the group for group.v2.join.
    let d = group_events(&group_update(
        GroupNotificationAction::add()
            .participants(vec![member("999@s.whatsapp.net", None)])
            .build(),
        None,
    ));
    assert!(d.joined);
}

#[test]
fn golden_group_v2_update_and_join_requests() {
    for (action, group) in [
        (
            GroupNotificationAction::subject()
                .subject("New".into())
                .build(),
            json!({"id": "120363000000000001@g.us", "subject": "New"}),
        ),
        (
            GroupNotificationAction::description()
                .id("D1".into())
                .description("About".into())
                .build(),
            json!({"id": "120363000000000001@g.us", "description": "About"}),
        ),
        (
            GroupNotificationAction::Announce,
            json!({"id": "120363000000000001@g.us", "membersCanSendMessages": false}),
        ),
        (
            GroupNotificationAction::membership_approval_mode()
                .enabled(true)
                .build(),
            json!({"id": "120363000000000001@g.us", "newMembersApprovalRequired": true}),
        ),
        (
            GroupNotificationAction::invite().code("AbC".into()).build(),
            json!({"id": "120363000000000001@g.us", "invite": "https://chat.whatsapp.com/AbC"}),
        ),
    ] {
        let d = group_events(&group_update(action, None));
        assert_eq!(d.events.len(), 1);
        let (event, payload) = &d.events[0];
        assert_eq!(*event, "group.v2.update");
        assert_eq!(payload["group"], group);
        assert_eq!(payload["timestamp"], 1_700_000_000_000i64);
        assert_schema("GroupV2UpdateEvent", payload);
        assert_schema("WebhookGroupV2Update", &env(event, payload.clone()));
    }
    // Locking info changes nothing GroupInfo carries.
    assert!(
        group_events(&group_update(
            GroupNotificationAction::locked().build(),
            None
        ))
        .events
        .is_empty()
    );

    let d = group_events(&group_update(
        GroupNotificationAction::created_membership_requests()
            .request_method(Default::default())
            .requests(vec![member("179@lid", Some("111@s.whatsapp.net"))])
            .build(),
        None,
    ));
    let (event, payload) = &d.events[0];
    assert_eq!(*event, "group.v2.participants.join-request");
    assert_eq!(payload["action"], "created");
    assert_eq!(payload["requesterId"], "179@lid");
    assert_eq!(payload["requesterPn"], "111@c.us");
    assert_eq!(payload["requestMethod"], "invite_link");
    assert_schema("GroupV2ParticipantsJoinRequestEvent", payload);
    assert_schema(
        "WebhookGroupV2ParticipantsJoinRequest",
        &env(event, payload.clone()),
    );

    // One wire change, two meanings: by the requester (revoked) or not.
    let requester = Jid::from_str("179@lid").unwrap();
    for (by, action) in [(Some("179@lid"), "revoked"), (Some("222@lid"), "rejected")] {
        let d = group_events(&group_update(
            GroupNotificationAction::revoked_membership_requests()
                .participants(vec![requester.clone()])
                .build(),
            by,
        ));
        assert_eq!(d.events[0].1["action"], action);
    }
}

/// What WhatsApp really sends for an invite-link request: an empty
/// `<created_membership_requests>` authored by the requester, and the same
/// author on `<revoked_membership_requests>` when they cancel.
#[test]
fn golden_group_join_request_from_notification_author() {
    let by_requester = |action| {
        let mut u = group_update(action, Some("179@lid"));
        u.participant_pn = Some(Jid::from_str("111@s.whatsapp.net").unwrap());
        u
    };
    let d = group_events(&by_requester(
        GroupNotificationAction::created_membership_requests()
            .request_method(Default::default())
            .requests(vec![])
            .build(),
    ));
    assert_eq!(d.events.len(), 1);
    let (event, payload) = &d.events[0];
    assert_eq!(*event, "group.v2.participants.join-request");
    assert_eq!(payload["action"], "created");
    assert_eq!(payload["requesterId"], "179@lid");
    assert_eq!(payload["requesterPn"], "111@c.us");
    assert_schema("GroupV2ParticipantsJoinRequestEvent", payload);

    let d = group_events(&by_requester(
        GroupNotificationAction::revoked_membership_requests()
            .participants(vec![Jid::from_str("179@lid").unwrap()])
            .build(),
    ));
    assert_eq!(d.events[0].1["action"], "revoked");
    assert_eq!(d.events[0].1["requesterPn"], "111@c.us");
}

#[test]
fn golden_group_v2_join_and_shapes() {
    let mut meta = GroupMetadata::new(Jid::from_str("120363000000000001@g.us").unwrap());
    meta.subject = Some("Tes".into());
    meta.is_announcement = true;
    let mut admin = GroupParticipant::new(Jid::from_str("179@lid").unwrap());
    admin.phone_number = Some(Jid::from_str("111@s.whatsapp.net").unwrap());
    admin.participant_type = ParticipantType::SuperAdmin;
    meta.participants = vec![
        admin,
        GroupParticipant::new(Jid::from_str("180@lid").unwrap()),
    ];

    let payload = groups::join_payload(&meta, 1_700_000_000_000, json!({}));
    assert_eq!(
        payload["group"],
        json!({
            "id": "120363000000000001@g.us",
            "subject": "Tes",
            "description": "",
            "participants": [
                {"id": "179@lid", "pn": "111@c.us", "role": "superadmin"},
                {"id": "180@lid", "pn": null, "role": "participant"},
            ],
            "membersCanAddNewMember": false,
            "membersCanSendMessages": false,
            "newMembersApprovalRequired": false,
        })
    );
    assert_schema("GroupV2JoinEvent", &payload);
    assert_schema("WebhookGroupV2Join", &env("group.v2.join", payload));

    let info = groups::group_info(&meta);
    assert_eq!(info["JID"], "120363000000000001@g.us");
    assert_eq!(info["Name"], "Tes");
    assert_eq!(info["IsAnnounce"], true);
    assert_eq!(info["Participants"][0]["JID"], "179@lid");
    assert_eq!(info["Participants"][0]["LID"], "179@lid");
    assert_eq!(info["Participants"][0]["PhoneNumber"], "111@s.whatsapp.net");
    assert_eq!(info["Participants"][0]["IsAdmin"], true);
    assert_eq!(info["Participants"][0]["IsSuperAdmin"], true);
    assert_eq!(info["GroupCreated"], "0001-01-01T00:00:00Z");

    assert_eq!(
        groups::participant_tag(&meta, "179@lid"),
        json!({"id": "179@lid", "tag": null, "timestamp": null})
    );
    // Tags seen in messages win over metadata, by any address.
    let tags = groups::Tags::default();
    tags.record(
        "120363000000000001@g.us",
        "179@lid",
        Some("Ketua".into()),
        5,
    );
    assert_eq!(
        tags.one(&meta, "111@c.us"),
        json!({"id": "179@lid", "tag": "Ketua", "timestamp": 5})
    );
    assert_eq!(
        Value::Array(tags.merged(&meta)),
        json!([{"id": "179@lid", "tag": "Ketua", "timestamp": 5}])
    );
    tags.record("120363000000000001@g.us", "179@lid", None, 6);
    assert!(tags.merged(&meta).is_empty());
    assert_eq!(tags.one(&meta, "179@lid")["tag"], Value::Null);
}

#[test]
fn golden_group_v2_participants_tag() {
    let mut pm = proto::message::ProtocolMessage::default();
    pm.r#type = Some(proto::message::protocol_message::Type::GroupMemberLabelChange);
    let mut label = proto::MemberLabel::default();
    label.label = Some("Bendahara".into());
    pm.member_label = MessageField::some(label);
    let mut m = proto::Message::default();
    m.protocol_message = MessageField::some(pm);
    let mut msg = incoming("120363000000000001@g.us", "179@lid", false, m);
    msg.sender_alt = Some(Jid::from_str("111@s.whatsapp.net").unwrap());
    let events = events::derived_events(&msg, Source::App, &own("999@s.whatsapp.net"));
    let (event, payload) = events
        .iter()
        .find(|(e, _)| *e == "group.v2.participants.tag")
        .unwrap();
    assert_eq!(payload["group"], json!({"id": "120363000000000001@g.us"}));
    assert_eq!(
        payload["participant"],
        json!({"id": "179@lid", "pn": "111@c.us"})
    );
    assert_eq!(payload["tag"], "Bendahara");
    assert_eq!(payload["timestamp"], 1_700_000_000);
    assert_schema("GroupV2ParticipantsTagEvent", payload);
    assert_schema(
        "WebhookGroupV2ParticipantsTag",
        &env(event, payload.clone()),
    );
}

#[tokio::test]
async fn groups_validate_first() {
    let h = open().await;
    let (status, _) = call(&h.app, "DELETE", "/api/default/groups/1@g.us", None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    let g = "/api/default/groups/1@g.us";
    for (method, path, body, message) in [
        (
            "POST",
            "/api/default/groups".to_owned(),
            Some(json!({})),
            json!([
                "name should not be empty",
                "participants should not be empty"
            ]),
        ),
        (
            "GET",
            "/api/default/groups?sortBy=age".to_owned(),
            None,
            json!(["sortBy must be one of the following values: id, subject"]),
        ),
        (
            "GET",
            "/api/default/groups?exclude=x".to_owned(),
            None,
            json!(["each value in exclude must be one of the following values: , participants"]),
        ),
        (
            "GET",
            "/api/default/groups/join-info".to_owned(),
            None,
            json!(["code should not be empty"]),
        ),
        (
            "POST",
            "/api/default/groups/join".to_owned(),
            Some(json!({})),
            json!(["code should not be empty"]),
        ),
        (
            "PUT",
            format!("{g}/settings/security/info-admin-only"),
            Some(json!({})),
            json!([
                "adminsOnly should not be empty",
                "adminsOnly must be a boolean value"
            ]),
        ),
        (
            "PUT",
            format!("{g}/settings/security/member-add-mode"),
            Some(json!({"membersCanAddNewMember": "yes"})),
            json!(["membersCanAddNewMember must be a boolean value"]),
        ),
        (
            "POST",
            format!("{g}/participants/add"),
            Some(json!({})),
            json!(["participants should not be empty"]),
        ),
        (
            "PUT",
            format!("{g}/picture"),
            Some(json!({})),
            json!(["file should not be empty"]),
        ),
        (
            "PUT",
            format!("{g}/subject"),
            Some(json!({})),
            json!(["subject must be a string"]),
        ),
    ] {
        let (status, got) = call(&h.app, method, &path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {got}");
        assert_eq!(got["message"], message, "{method} {path}");
    }
    for (method, path, body) in [
        ("GET", "/api/default/groups".to_owned(), None),
        ("GET", "/api/default/groups/count".to_owned(), None),
        ("POST", "/api/default/groups/refresh".to_owned(), None),
        ("GET", g.to_owned(), None),
        ("POST", format!("{g}/leave"), None),
        ("GET", format!("{g}/picture"), None),
        (
            "GET",
            format!("{g}/settings/security/messages-admin-only"),
            None,
        ),
        (
            "PUT",
            format!("{g}/settings/security/membership-approval"),
            Some(json!({"newMembersApprovalRequired": true})),
        ),
        ("GET", format!("{g}/participants/join-requests"), None),
        ("GET", format!("{g}/invite-code"), None),
        ("GET", format!("{g}/participants"), None),
        ("GET", format!("{g}/participants/v2"), None),
        ("GET", format!("{g}/participants/v2/tags/my"), None),
        (
            "PUT",
            format!("{g}/participants/v2/tags/my"),
            Some(json!({"tag": "x"})),
        ),
        (
            "POST",
            format!("{g}/admin/promote"),
            Some(json!({"participants": [{"id": "1@c.us"}]})),
        ),
    ] {
        let (status, got) = call(&h.app, method, &path, body).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {path}: {got}"
        );
    }
}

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
        ("get", "/api/{session}/profile"),
        ("put", "/api/{session}/profile/name"),
        ("put", "/api/{session}/profile/status"),
        ("put", "/api/{session}/profile/picture"),
        ("delete", "/api/{session}/profile/picture"),
        ("post", "/api/{session}/presence"),
        ("get", "/api/{session}/presence"),
        ("get", "/api/{session}/presence/{chatId}"),
        ("post", "/api/{session}/presence/{chatId}/subscribe"),
        ("post", "/api/{session}/calls/reject"),
        ("post", "/api/sendSticker"),
        ("post", "/api/send/link-custom-preview"),
        ("post", "/api/forwardMessage"),
        ("put", "/api/star"),
        ("post", "/api/reply"),
        ("post", "/api/sendLinkPreview"),
        ("post", "/api/send/buttons/reply"),
        ("get", "/api/{session}/new-message-id"),
        ("get", "/api/contacts/all"),
        ("get", "/api/contacts"),
        ("get", "/api/contacts/about"),
        ("get", "/api/contacts/profile-picture"),
        ("post", "/api/contacts/block"),
        ("post", "/api/contacts/unblock"),
        ("get", "/api/{session}/contacts/{id}"),
        ("put", "/api/{session}/contacts/{chatId}"),
        ("post", "/api/sendPollVote"),
        ("get", "/api/{session}/chats"),
        ("get", "/api/{session}/chats/overview"),
        ("post", "/api/{session}/chats/overview"),
        ("delete", "/api/{session}/chats/{chatId}"),
        ("get", "/api/{session}/chats/{chatId}/picture"),
        ("get", "/api/{session}/chats/{chatId}/messages"),
        ("delete", "/api/{session}/chats/{chatId}/messages"),
        ("post", "/api/{session}/chats/{chatId}/messages/read"),
        ("get", "/api/{session}/chats/{chatId}/messages/{messageId}"),
        (
            "delete",
            "/api/{session}/chats/{chatId}/messages/{messageId}",
        ),
        ("put", "/api/{session}/chats/{chatId}/messages/{messageId}"),
        (
            "post",
            "/api/{session}/chats/{chatId}/messages/{messageId}/pin",
        ),
        (
            "post",
            "/api/{session}/chats/{chatId}/messages/{messageId}/unpin",
        ),
        ("post", "/api/{session}/chats/{chatId}/archive"),
        ("post", "/api/{session}/chats/{chatId}/unarchive"),
        ("post", "/api/{session}/chats/{chatId}/unread"),
        ("get", "/api/messages"),
        ("post", "/api/{session}/groups"),
        ("get", "/api/{session}/groups"),
        ("get", "/api/{session}/groups/join-info"),
        ("post", "/api/{session}/groups/join"),
        ("get", "/api/{session}/groups/count"),
        ("post", "/api/{session}/groups/refresh"),
        ("get", "/api/{session}/groups/{id}"),
        ("delete", "/api/{session}/groups/{id}"),
        ("post", "/api/{session}/groups/{id}/leave"),
        ("get", "/api/{session}/groups/{id}/picture"),
        ("put", "/api/{session}/groups/{id}/picture"),
        ("delete", "/api/{session}/groups/{id}/picture"),
        ("put", "/api/{session}/groups/{id}/description"),
        ("put", "/api/{session}/groups/{id}/subject"),
        (
            "put",
            "/api/{session}/groups/{id}/settings/security/info-admin-only",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/settings/security/info-admin-only",
        ),
        (
            "put",
            "/api/{session}/groups/{id}/settings/security/messages-admin-only",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/settings/security/messages-admin-only",
        ),
        (
            "put",
            "/api/{session}/groups/{id}/settings/security/member-add-mode",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/settings/security/member-add-mode",
        ),
        (
            "put",
            "/api/{session}/groups/{id}/settings/security/member-share-history-mode",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/settings/security/member-share-history-mode",
        ),
        (
            "put",
            "/api/{session}/groups/{id}/settings/security/membership-approval",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/settings/security/membership-approval",
        ),
        (
            "get",
            "/api/{session}/groups/{id}/participants/join-requests",
        ),
        (
            "post",
            "/api/{session}/groups/{id}/participants/join-requests/approve",
        ),
        (
            "post",
            "/api/{session}/groups/{id}/participants/join-requests/reject",
        ),
        ("get", "/api/{session}/groups/{id}/invite-code"),
        ("post", "/api/{session}/groups/{id}/invite-code/revoke"),
        ("get", "/api/{session}/groups/{id}/participants"),
        ("get", "/api/{session}/groups/{id}/participants/v2"),
        ("get", "/api/{session}/groups/{id}/participants/v2/tags"),
        ("get", "/api/{session}/groups/{id}/participants/v2/tags/my"),
        ("put", "/api/{session}/groups/{id}/participants/v2/tags/my"),
        (
            "get",
            "/api/{session}/groups/{id}/participants/v2/tags/{participantId}",
        ),
        ("post", "/api/{session}/groups/{id}/participants/add"),
        ("post", "/api/{session}/groups/{id}/participants/remove"),
        ("post", "/api/{session}/groups/{id}/admin/promote"),
        ("post", "/api/{session}/groups/{id}/admin/demote"),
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
            include_raw: false,
            create_default: false,
            restore_paired: false,
            full_history: None,
            pacing: None,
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
            env_proxy: None,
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
async fn noweb_full_sync_requests_the_full_history_on_pairing() {
    let h = open().await;
    let full = |on: bool| json!({"noweb": {"store": {"enabled": true, "fullSync": on}}});
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "s1", "start": false, "config": full(true)})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let session = h.waha.get("s1").await.unwrap();
    assert_eq!(
        session.device.full_history(&h.waha.manager),
        Some(crate::device::FullHistory {
            days: 3650,
            size_mb: 10240
        })
    );

    let (status, body) = call(
        &h.app,
        "PUT",
        "/api/sessions/s1",
        Some(json!({"config": full(false)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(session.device.full_history(&h.waha.manager), None);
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

#[tokio::test]
async fn profile_presence_calls_validate_first() {
    let h = open().await;
    // WAHA checks the body before the session.
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/default/presence",
        Some(json!({"presence": "online", "chatId": "111@c.us"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"detail": "'online' presence works on the global scope and doesn't require 'chatId' field."})
    );
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/default/presence",
        Some(json!({"presence": "typing"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"detail": "'typing' presence requires 'chatId' field."})
    );
    let (status, _) = call(
        &h.app,
        "POST",
        "/api/default/presence",
        Some(json!({"presence": "away"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = call(&h.app, "POST", "/api/default/calls/reject", Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!(["from should not be empty", "id should not be empty"])
    );
    let (status, body) = call(&h.app, "PUT", "/api/default/profile/name", Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!(["name should not be empty"]));

    for (method, path, body) in [
        ("GET", "/api/default/profile", None),
        (
            "PUT",
            "/api/default/profile/status",
            Some(json!({"status": "hi"})),
        ),
        ("DELETE", "/api/default/profile/picture", None),
        ("GET", "/api/default/presence", None),
        ("GET", "/api/default/presence/111@c.us", None),
        ("POST", "/api/default/presence/111@c.us/subscribe", None),
    ] {
        let (status, body) = call(&h.app, method, path, body).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {path}: {body}"
        );
    }
}

#[test]
fn contact_shape() {
    use crate::storage::chat::Contact;
    let c = Contact {
        jid: "111@s.whatsapp.net".into(),
        first_name: "Ann".into(),
        full_name: "Ann Lee".into(),
        push_name: "annie".into(),
        ..Default::default()
    };
    assert_eq!(
        super::routes::contacts::contact_json("111@s.whatsapp.net", Some(&c)),
        json!({"id": "111@c.us", "name": "Ann Lee", "pushname": "annie"})
    );
    assert_eq!(
        super::routes::contacts::contact_json("179@lid", None),
        json!({"id": "179@lid", "name": null, "pushname": null})
    );
}

#[tokio::test]
async fn chatting_extras_and_contacts_validate_first() {
    let h = open().await;
    for path in ["/api/sendLinkPreview", "/api/send/buttons/reply"] {
        let (status, body) = call(&h.app, "POST", path, Some(json!({}))).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{path}");
        assert_eq!(body["statusCode"], 501);
        assert_eq!(body["error"], "Not Implemented");
        assert!(
            body["message"]
                .as_str()
                .unwrap()
                .starts_with("The method is not implemented by 'GOWS' engine.")
        );
    }
    for (method, path, body, missing) in [
        (
            "POST",
            "/api/forwardMessage",
            json!({}),
            json!([
                "chatId should not be empty",
                "messageId should not be empty"
            ]),
        ),
        (
            "PUT",
            "/api/star",
            json!({"chatId": "1@c.us"}),
            json!(["messageId should not be empty", "star should not be empty"]),
        ),
        (
            "POST",
            "/api/send/link-custom-preview",
            json!({"chatId": "1@c.us", "text": "x"}),
            json!(["preview should not be empty"]),
        ),
        (
            "POST",
            "/api/contacts/block",
            json!({}),
            json!(["contactId should not be empty"]),
        ),
        (
            "PUT",
            "/api/default/contacts/1@c.us",
            json!({"firstName": "A"}),
            json!(["lastName should not be empty"]),
        ),
    ] {
        let (status, got) = call(&h.app, method, path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {got}");
        assert_eq!(got["message"], missing, "{method} {path}");
    }
    let (status, _) = call(&h.app, "GET", "/api/contacts/all?sortBy=age", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&h.app, "GET", "/api/contacts?session=default", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for (method, path) in [
        ("GET", "/api/default/new-message-id"),
        ("GET", "/api/contacts/all"),
        ("GET", "/api/contacts?contactId=1@c.us"),
        ("GET", "/api/contacts/profile-picture?contactId=1@c.us"),
        ("GET", "/api/default/contacts/1@c.us"),
    ] {
        let (status, body) = call(&h.app, method, path, None).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {path}: {body}"
        );
    }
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

// ---- Stage 3: labels, channels, status, lids, events ----

#[test]
fn stage3_routes_exist_in_spec() {
    let routes = [
        ("get", "/api/{session}/labels"),
        ("post", "/api/{session}/labels"),
        ("put", "/api/{session}/labels/{labelId}"),
        ("delete", "/api/{session}/labels/{labelId}"),
        ("get", "/api/{session}/labels/chats/{chatId}"),
        ("put", "/api/{session}/labels/chats/{chatId}"),
        ("get", "/api/{session}/labels/{labelId}/chats"),
        ("get", "/api/{session}/lids"),
        ("get", "/api/{session}/lids/count"),
        ("get", "/api/{session}/lids/{lid}"),
        ("get", "/api/{session}/lids/pn/{phoneNumber}"),
        ("post", "/api/{session}/events"),
        ("post", "/api/{session}/status/text"),
        ("post", "/api/{session}/status/image"),
        ("post", "/api/{session}/status/voice"),
        ("post", "/api/{session}/status/video"),
        ("post", "/api/{session}/status/delete"),
        ("get", "/api/{session}/status/new-message-id"),
        ("get", "/api/{session}/channels"),
        ("post", "/api/{session}/channels"),
        ("get", "/api/{session}/channels/{id}"),
        ("delete", "/api/{session}/channels/{id}"),
        ("get", "/api/{session}/channels/{id}/messages/preview"),
        ("post", "/api/{session}/channels/{id}/follow"),
        ("post", "/api/{session}/channels/{id}/unfollow"),
        ("post", "/api/{session}/channels/{id}/mute"),
        ("post", "/api/{session}/channels/{id}/unmute"),
        ("post", "/api/{session}/channels/search/by-view"),
        ("post", "/api/{session}/channels/search/by-text"),
        ("get", "/api/{session}/channels/search/views"),
        ("get", "/api/{session}/channels/search/countries"),
        ("get", "/api/{session}/channels/search/categories"),
    ];
    for (method, path) in routes {
        assert!(
            SPEC["paths"][path].get(method).is_some(),
            "{method} {path} not in openapi.json"
        );
    }
}

fn label_edit(
    deleted: bool,
    full_sync: bool,
) -> crate::wa::sdk::wacore::types::events::LabelEditUpdate {
    use proto::sync_action_value::label_edit_action::ListType;
    let mut action = proto::sync_action_value::LabelEditAction::default();
    if deleted {
        action.deleted = Some(true);
    } else {
        action.name = Some("Lead".into());
        action.color = Some(1);
        action.r#type = Some(ListType::CUSTOM);
        action.is_active = Some(true);
    }
    crate::wa::sdk::wacore::types::events::LabelEditUpdate::builder()
        .label_id("3".into())
        .timestamp(crate::wa::sdk::wacore::time::from_millis(0).unwrap())
        .action(Box::new(action))
        .sync_origin(
            crate::wa::sdk::wacore::types::events::AppStateSyncOrigin::from_full_sync(full_sync),
        )
        .build()
}

#[test]
fn golden_label_upsert_and_deleted() {
    let (event, payload) = super::labels::edit_event(&label_edit(false, false)).unwrap();
    assert_eq!(event, "label.upsert");
    assert_eq!(
        payload,
        json!({"id": "3", "name": "Lead", "color": 1, "colorHex": "#64c4ff", "type": 5, "isActive": true})
    );
    assert_schema("Label", &payload);
    assert_schema("WAHAWebhookLabelUpsert", &env(event, payload));

    let (event, payload) = super::labels::edit_event(&label_edit(true, false)).unwrap();
    assert_eq!(event, "label.deleted");
    assert_eq!(payload["id"], "3");
    assert_schema("WAHAWebhookLabelDeleted", &env(event, payload));

    assert!(super::labels::edit_event(&label_edit(false, true)).is_none());
}

#[test]
fn golden_label_chat_added_and_deleted() {
    for (labeled, name, schema) in [
        (true, "label.chat.added", "WAHAWebhookLabelChatAdded"),
        (false, "label.chat.deleted", "WAHAWebhookLabelChatDeleted"),
    ] {
        let mut action = proto::sync_action_value::LabelAssociationAction::default();
        action.labeled = Some(labeled);
        let update = crate::wa::sdk::wacore::types::events::LabelAssociationUpdate::builder()
            .label_id("3".into())
            .chat_jid(Jid::from_str("111:2@s.whatsapp.net").unwrap())
            .timestamp(crate::wa::sdk::wacore::time::from_millis(0).unwrap())
            .action(Box::new(action))
            .sync_origin(crate::wa::sdk::wacore::types::events::AppStateSyncOrigin::Incremental)
            .build();
        let (event, payload) = super::labels::association_event(&update).unwrap();
        assert_eq!(event, name);
        assert_eq!(
            payload,
            json!({"labelId": "3", "label": null, "chatId": "111@c.us"})
        );
        assert_schema("LabelChatAssociation", &payload);
        assert_schema(schema, &env(event, payload));
    }
}

fn event_response_message(chat: &str, participant: Option<&str>) -> proto::Message {
    let mut key = proto::MessageKey::default();
    key.remote_jid = Some(chat.into());
    key.from_me = Some(true);
    key.id = Some("EVT1".into());
    key.participant = participant.map(str::to_owned);
    let mut enc = proto::message::EncEventResponseMessage::default();
    enc.event_creation_message_key = MessageField::some(key);
    enc.enc_payload = Some(vec![1, 2, 3]);
    enc.enc_iv = Some(vec![0; 12]);
    let mut m = proto::Message::default();
    m.enc_event_response_message = MessageField::some(enc);
    m
}

#[test]
fn golden_event_response_and_failed() {
    let me = own("999@s.whatsapp.net");
    let m = incoming(
        "123-456@g.us",
        "111@s.whatsapp.net",
        false,
        event_response_message("123-456@g.us", Some("999@s.whatsapp.net")),
    );
    assert!(super::rsvp::is_response(&m.message));
    assert!(!message::is_regular(&m.message));
    let key = events::OurKey::new(
        m.message
            .enc_event_response_message
            .as_option()
            .unwrap()
            .event_creation_message_key
            .as_option()
            .unwrap(),
        &me,
        "123-456@g.us",
    );
    let mut response = proto::message::EventResponseMessage::default();
    response.response = Some(proto::message::event_response_message::EventResponseType::GOING);
    response.timestamp_ms = Some(1_700_000_000_123);
    let payload = super::rsvp::response_payload(&m, Source::App, &key, &me, Some(&response));
    assert_eq!(
        payload["eventResponse"],
        json!({"response": "GOING", "timestampMs": 1_700_000_000_123i64, "extraGuestCount": 0})
    );
    assert_eq!(
        payload["eventCreationKey"]["id"],
        "true_123-456@g.us_EVT1_999@c.us"
    );
    assert_eq!(payload["participant"], "111@c.us");
    assert_schema("EventResponsePayload", &payload);
    assert_schema("WAHAWebhookEventResponse", &env("event.response", payload));

    let failed = super::rsvp::response_payload(&m, Source::App, &key, &me, None);
    assert!(failed["eventResponse"].is_null());
    assert_schema(
        "WAHAWebhookEventResponseFailed",
        &env("event.response.failed", failed),
    );
}

#[test]
fn event_response_decrypts_with_stored_secret() {
    use crate::wa::sdk::wacore::event::{
        decrypt_event_response_with_secret, encrypt_event_response_with_secret,
    };
    let secret = crate::wa::sdk::MessageSecret::from_bytes([7u8; 32]);
    let mut response = proto::message::EventResponseMessage::default();
    response.response = Some(proto::message::event_response_message::EventResponseType::MAYBE);
    response.extra_guest_count = Some(2);
    let (payload, iv) = encrypt_event_response_with_secret(
        &response,
        &secret,
        "EVT1",
        "999@s.whatsapp.net",
        "111@s.whatsapp.net",
    )
    .unwrap();
    let opened = decrypt_event_response_with_secret(
        &payload,
        &iv,
        &secret,
        "EVT1",
        "999@s.whatsapp.net",
        "111@s.whatsapp.net",
    )
    .unwrap();
    assert_eq!(
        super::rsvp::response_json(&opened),
        json!({"response": "MAYBE", "timestampMs": null, "extraGuestCount": 2})
    );
}

#[test]
fn stage3_response_shapes() {
    assert_schema(
        "LidToPhoneNumber",
        &super::routes::lids::mapping_json(Some("1@lid"), Some("2@c.us")),
    );
    assert_schema(
        "LidToPhoneNumber",
        &super::routes::lids::mapping_json(Some("1@lid"), None),
    );
    let mut label = crate::wa::sdk::wacore::types::labels::ChatLabel::custom("1", "Lead");
    label.color = Some(0);
    let value = super::labels::label_json(&label);
    assert_eq!(value["colorHex"], "#ff9485");
    assert_schema("Label", &value);
    for (list, key, schema) in [
        (&super::channels::VIEWS[..], "value", "ChannelView"),
        (&super::channels::CATEGORIES[..], "value", "ChannelCategory"),
        (&super::channels::COUNTRIES[..], "code", "ChannelCountry"),
    ] {
        for (k, v) in list {
            assert_schema(schema, &json!({key: k, "name": v}));
        }
    }
}

#[tokio::test]
async fn stage3_validate_first() {
    let h = open().await;
    for (method, path, body, message) in [
        (
            "POST",
            "/api/default/labels",
            json!({"name": ""}),
            json!(["name should not be empty"]),
        ),
        (
            "POST",
            "/api/default/events",
            json!({}),
            json!(["chatId should not be empty", "event should not be empty"]),
        ),
        (
            "POST",
            "/api/default/events",
            json!({"chatId": "1@c.us", "event": {"name": "x", "startTime": "soon"}}),
            json!(["event.startTime must be a number conforming to the specified constraints"]),
        ),
        (
            "POST",
            "/api/default/status/text",
            json!({}),
            json!(["text should not be empty"]),
        ),
        (
            "POST",
            "/api/default/status/image",
            json!({}),
            json!(["file should not be empty"]),
        ),
        (
            "POST",
            "/api/default/status/delete",
            json!({}),
            json!(["id should not be empty"]),
        ),
        (
            "POST",
            "/api/default/channels",
            json!({}),
            json!(["name should not be empty"]),
        ),
        (
            "PUT",
            "/api/default/labels/chats/1@c.us",
            json!({}),
            json!(["labels must be an array"]),
        ),
        (
            "POST",
            "/api/default/channels/search/by-view",
            json!({"view": 1, "countries": [], "categories": "NEWS", "limit": "5", "startCursor": null}),
            json!([
                "view must be a string",
                "countries must contain at least 1 elements",
                "categories must be an array",
                "limit must be a number conforming to the specified constraints",
                "startCursor must be a string",
            ]),
        ),
        (
            "POST",
            "/api/default/channels/search/by-text",
            json!({"text": "", "categories": [1]}),
            json!([
                "text should not be empty",
                "each value in categories must be a string",
            ]),
        ),
    ] {
        let (status, got) = call(&h.app, method, path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}: {got}");
        assert_eq!(got["message"], message, "{method} {path}");
    }
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/default/labels",
        Some(json!({"name": "Lead"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["message"], "'color' or 'colorHex' is required");
    let (status, body) = call(&h.app, "GET", "/api/default/lids/123@c.us", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["message"], "Invalid LID - it must end with @lid");
    let (status, _) = call(
        &h.app,
        "GET",
        "/api/default/channels/1@newsletter/messages/preview?limit=x",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for (method, path) in [
        ("GET", "/api/default/labels"),
        ("GET", "/api/default/labels/chats/1@c.us"),
        ("GET", "/api/default/labels/1/chats"),
        ("GET", "/api/default/lids"),
        ("GET", "/api/default/lids/count"),
        ("GET", "/api/default/lids/123"),
        ("GET", "/api/default/lids/pn/123@c.us"),
        ("GET", "/api/default/status/new-message-id"),
        ("GET", "/api/default/channels"),
        ("GET", "/api/default/channels/1@newsletter"),
        ("GET", "/api/default/channels/search/views"),
        ("POST", "/api/default/channels/1@newsletter/follow"),
        ("POST", "/api/default/channels/search/by-text"),
        ("POST", "/api/default/channels/search/by-view"),
    ] {
        let (status, body) = call(&h.app, method, path, None).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{method} {path}: {body}"
        );
    }
    // A LID answers itself without a session lookup.
    let (status, body) = call(&h.app, "GET", "/api/default/lids/pn/5@lid", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"lid": "5@lid", "pn": null}));
}

#[test]
fn channel_search_result_shape() {
    let got = super::channels::list_result(&json!({"xwa2_newsletters_directory_list": {
        "page_info": {
            "hasNextPage": true, "hasPreviousPage": false,
            "startCursor": null, "endCursor": "next",
        },
        "result": [
            {
                "id": "120363123456789@newsletter",
                "thread_metadata": {
                    "name": {"text": "News"},
                    "description": {"text": "Daily"},
                    "invite": "0029Va",
                    "subscribers_count": "1234",
                    "verification": "VERIFIED",
                    "picture": {"direct_path": "/m1/v/x"},
                },
            },
            {"id": null, "state": {"type": "NON_EXISTING"}},
        ],
    }}))
    .unwrap();
    assert_schema("ChannelListResult", &got);
    assert_eq!(
        got,
        json!({
            "page": {
                "startCursor": null, "endCursor": "next",
                "hasNextPage": true, "hasPreviousPage": false,
            },
            "channels": [{
                "id": "120363123456789@newsletter",
                "name": "News",
                "description": "Daily",
                "invite": "https://whatsapp.com/channel/0029Va",
                "picture": "https://mmg.whatsapp.net/m1/v/x",
                "preview": null,
                "verified": true,
                "subscribersCount": 1234,
            }],
        })
    );
    assert!(super::channels::list_result(&json!({})).is_none());
}

/// An RSVP end to end: the event kept through the session store (as
/// `remember` does), an encrypted response keyed by the creator's LID and
/// the responder's PN, opened via the PN/LID form pairs, then the webhook.
#[tokio::test]
async fn rsvp_opens_with_kept_event_and_alias_forms() {
    use crate::wa::sdk::wacore::event::encrypt_event_response_with_secret;
    let h = open().await;
    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "default", "start": false})),
    )
    .await;
    let secret = vec![9u8; 32];
    let mut event = proto::message::EventMessage::default();
    event.name = Some("Launch".into());
    let mut created = proto::Message::default();
    created.event_message = MessageField::some(event);
    let mut info = proto::MessageContextInfo::default();
    info.message_secret = Some(secret.clone());
    created.message_context_info = MessageField::some(info);
    assert_eq!(super::rsvp::creation(&created), Some(secret.clone()));
    h.waha
        .store
        .save_poll(crate::storage::waha_session::WahaPoll {
            device_id: "default".into(),
            message_id: "EVT1".into(),
            chat_jid: "111@s.whatsapp.net".into(),
            creator_jid: "999@s.whatsapp.net".into(),
            from_me: true,
            secret: secret.clone(),
            options: "[]".into(),
            created_at: 1,
        })
        .await
        .unwrap();
    let stored = h.waha.store.poll("default", "EVT1").await.unwrap().unwrap();

    let mut response = proto::message::EventResponseMessage::default();
    response.response = Some(proto::message::event_response_message::EventResponseType::GOING);
    response.timestamp_ms = Some(1_700_000_000_000);
    let secret = crate::wa::sdk::MessageSecret::try_from(secret.as_slice()).unwrap();
    let (payload, iv) = encrypt_event_response_with_secret(
        &response,
        &secret,
        "EVT1",
        "555@lid",
        "111@s.whatsapp.net",
    )
    .unwrap();
    let mut m = event_response_message("999@s.whatsapp.net", None);
    {
        let enc = m.enc_event_response_message.as_option_mut().unwrap();
        enc.enc_payload = Some(payload);
        enc.enc_iv = Some(iv.to_vec());
        // The responder's view of our event: their chat with us, not theirs.
        enc.event_creation_message_key
            .as_option_mut()
            .unwrap()
            .from_me = Some(false);
    }
    let enc = m.enc_event_response_message.as_option().unwrap().clone();
    let pn_only = super::rsvp::open_stored(
        &stored,
        &enc,
        &["999@s.whatsapp.net".into()],
        &["111@s.whatsapp.net".into()],
    );
    assert!(pn_only.is_none(), "the creator signed with its LID");
    let opened = super::rsvp::open_stored(
        &stored,
        &enc,
        &["999@s.whatsapp.net".into(), "555@lid".into()],
        &["111@s.whatsapp.net".into()],
    )
    .unwrap();

    let me = own("999@s.whatsapp.net");
    let msg = incoming("111@s.whatsapp.net", "111@s.whatsapp.net", false, m);
    let key = events::OurKey::new(
        enc.event_creation_message_key.as_option().unwrap(),
        &me,
        "111@s.whatsapp.net",
    );
    let payload = super::rsvp::response_payload(&msg, Source::App, &key, &me, Some(&opened));
    assert_eq!(payload["eventResponse"]["response"], "GOING");
    assert_eq!(payload["eventCreationKey"]["id"], "true_111@c.us_EVT1");
    assert_schema("WAHAWebhookEventResponse", &env("event.response", payload));
}

// ---- Stage 4: observability, media, proxy, timelock and capping ----

#[test]
fn stage4_routes_exist_in_spec() {
    let routes = [
        ("get", "/api/server/status"),
        ("get", "/api/server/environment"),
        ("post", "/api/server/stop"),
        ("post", "/api/{session}/media/convert/voice"),
        ("post", "/api/{session}/media/convert/video"),
        ("post", "/api/proxy/info"),
        ("post", "/api/proxy/probe/connect"),
        ("post", "/api/proxy/probe/http"),
        ("post", "/api/proxy/probe/exit-ip"),
        ("post", "/api/proxy/probe/websocket"),
        ("post", "/api/sessions/{session}/proxy/info"),
        ("post", "/api/sessions/{session}/proxy/probe/connect"),
        ("post", "/api/sessions/{session}/proxy/probe/http"),
        ("post", "/api/sessions/{session}/proxy/probe/exit-ip"),
        ("post", "/api/sessions/{session}/proxy/probe/websocket"),
        ("get", "/api/sessions/{session}/timelock"),
        ("get", "/api/sessions/{session}/capping"),
    ];
    for (method, path) in routes {
        assert!(
            SPEC["paths"][path].get(method).is_some(),
            "{method} {path} not in openapi.json"
        );
    }
}

#[tokio::test]
async fn server_status_environment_stop() {
    let h = open().await;
    let (status, body) = call(&h.app, "GET", "/api/server/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_schema("ServerStatusResponse", &body);
    let (start, uptime) = (
        body["startTimestamp"].as_i64().unwrap(),
        body["uptime"].as_i64().unwrap(),
    );
    let now = chrono::Utc::now().timestamp_millis();
    assert!(start <= now && uptime >= 0 && start + uptime <= now + 5);
    assert_eq!(body["worker"]["id"], "");

    let (status, body) = call(&h.app, "GET", "/api/server/environment", None).await;
    assert_eq!(status, StatusCode::OK);
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert!(
        keys.iter()
            .all(|k| k.starts_with("WAHA_") || k.starts_with("WHATSAPP_") || *k == "DEBUG"),
        "{keys:?}"
    );
    let (status, body) = call(&h.app, "GET", "/api/server/environment?all=True", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("PATH").is_some() || std::env::var("PATH").is_err());
    let (status, body) = call(&h.app, "GET", "/api/server/environment?all=yes", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!(["all must be a boolean value"]));

    let (status, body) = call(
        &h.app,
        "POST",
        "/api/server/stop",
        Some(json!({"force": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!(["force must be a boolean value"]));
    // A bodiless POST is `{}`; the test build never signals the process.
    let (status, body) = call(&h.app, "POST", "/api/server/stop", None).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_schema("StopResponse", &body);
    assert_eq!(body, json!({"stopping": true}));
}

#[tokio::test]
async fn media_convert_needs_a_session() {
    let h = open().await;
    let (status, _) = call(
        &h.app,
        "POST",
        "/api/nope/media/convert/voice",
        Some(json!({"data": "AAAA"})),
    )
    .await;
    // `WorkingSessionParam`: a missing session is a 422.
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = call(
        &h.app,
        "POST",
        "/api/nope/media/convert/video",
        Some(json!({"url": "https://example.com/v.mp4"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn media_convert_answers_base64_file_for_json() {
    use axum::http::{HeaderMap, HeaderValue, header};
    let mut json_accept = HeaderMap::new();
    json_accept.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    let res = super::routes::media::file_response(
        &json_accept,
        b"OggS".to_vec(),
        super::routes::media::VOICE_MIME,
        "output.opus",
    );
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = super::routes::media::file_response(
        &HeaderMap::new(),
        b"mp4".to_vec(),
        super::routes::media::VIDEO_MIME,
        "output.mp4",
    );
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(
        res.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"output.mp4\""
    );
}

#[tokio::test]
async fn media_convert_json_body_is_base64_file() {
    let h = open().await;
    let req = Request::builder()
        .method("POST")
        .uri("/api/nope/media/convert/voice")
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let res = h.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // The JSON shape itself.
    let res = super::routes::media::file_response(
        &{
            let mut m = axum::http::HeaderMap::new();
            m.insert("accept", "application/json".parse().unwrap());
            m
        },
        vec![1, 2, 3],
        super::routes::media::VOICE_MIME,
        "output.opus",
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_schema("Base64File", &body);
    assert_eq!(
        body,
        json!({"mimetype": "audio/ogg; codecs=opus", "data": "AQID"})
    );
}

/// A port nothing listens on.
async fn closed_port() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    drop(l);
    addr
}

#[tokio::test]
async fn proxy_info_and_probe_shapes() {
    let h = open().await;
    let proxy = json!({"server": "proxy.example.com:3128", "username": "u", "password": "secret"});
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/proxy/info",
        Some(json!({"proxy": proxy})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_schema("ProxyInfo", &body);
    assert_eq!(
        body,
        json!({"source": "request", "url": "http://proxy.example.com:3128/", "username": "u"})
    );
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/proxy/info",
        Some(json!({"proxy": {"server": "ftp://h:1"}})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["message"],
        "Unsupported proxy scheme 'ftp' - use one of http, https, socks5"
    );

    let closed = closed_port().await;
    let p = json!({"server": closed});
    let cases = [
        (
            "/api/proxy/probe/connect",
            json!({"proxy": p, "timeout": 2000}),
            "ProxyConnectResult",
        ),
        (
            "/api/proxy/probe/http",
            json!({"proxy": p, "timeout": 2000}),
            "ProxyHttpResult",
        ),
        (
            "/api/proxy/probe/exit-ip",
            json!({"proxy": p, "timeout": 2000}),
            "ProxyExitIpResult",
        ),
        (
            "/api/proxy/probe/websocket",
            json!({"proxy": p, "timeout": 2000, "duration": 1000}),
            "ProxyWebSocketResult",
        ),
    ];
    for (path, req, schema_name) in cases {
        let (status, body) = call(&h.app, "POST", path, Some(req)).await;
        assert_eq!(status, StatusCode::CREATED, "{path}: {body}");
        assert_schema(schema_name, &body);
        assert_eq!(body["ok"], false, "{path}");
        assert_eq!(
            body["error"]["code"], "PROXY_CONNECTION_REFUSED",
            "{path}: {body}"
        );
    }
    let (_, body) = call(
        &h.app,
        "POST",
        "/api/proxy/probe/http",
        Some(json!({"proxy": p})),
    )
    .await;
    assert_eq!(body["url"], "https://web.whatsapp.com/");
    assert_eq!(body["method"], "HEAD");
    let (_, body) = call(
        &h.app,
        "POST",
        "/api/proxy/probe/exit-ip",
        Some(json!({"proxy": p})),
    )
    .await;
    assert_eq!(body["url"], "https://ifconfig.me/ip");
}

#[tokio::test]
async fn proxy_validate_first() {
    let h = open().await;
    let cases = [
        (
            "/api/proxy/info",
            json!({}),
            json!(["proxy should not be null or undefined"]),
        ),
        (
            "/api/proxy/probe/connect",
            json!({"proxy": {"server": "h:1", "scheme": "ftp"}, "timeout": 70000}),
            json!([
                "proxy.scheme must be one of the following values: http, https, socks5",
                "timeout must not be greater than 60000",
            ]),
        ),
        (
            "/api/proxy/probe/http",
            json!({"proxy": {"server": "h:1"}, "method": "POST", "url": "ws://x"}),
            json!([
                "url must be a URL address",
                "method must be one of the following values: GET, HEAD",
            ]),
        ),
        (
            "/api/proxy/probe/websocket",
            json!({"proxy": {"server": "h:1"}, "duration": 10, "pingInterval": -1, "url": "https://x"}),
            json!([
                "url must be a URL address",
                "duration must not be less than 1000",
                "pingInterval must not be less than 0",
            ]),
        ),
        (
            "/api/sessions/default/proxy/probe/connect",
            json!({"timeout": "10"}),
            json!([
                "timeout must not be greater than 60000",
                "timeout must not be less than 1000",
                "timeout must be an integer number",
            ]),
        ),
    ];
    for (path, req, messages) in cases {
        let (status, body) = call(&h.app, "POST", path, Some(req)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["message"], messages, "{path}");
    }
}

#[tokio::test]
async fn session_proxy_sources() {
    let h = open().await;
    let (status, body) = call(&h.app, "POST", "/api/sessions/nope/proxy/info", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], "Session not found");

    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "plain", "start": false})),
    )
    .await;
    let (status, body) = call(&h.app, "POST", "/api/sessions/plain/proxy/info", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["message"], "The session does not use a proxy");
    let (status, _) = call(
        &h.app,
        "POST",
        "/api/sessions/plain/proxy/probe/connect",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let closed = closed_port().await;
    let config =
        json!({"proxy": {"server": closed, "scheme": "socks5", "username": "u", "password": "p"}});
    let (status, _) = call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "proxied", "start": false, "config": config})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = call(&h.app, "POST", "/api/sessions/proxied/proxy/info", None).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_schema("ProxyInfo", &body);
    assert_eq!(
        body,
        json!({"source": "session", "url": format!("socks5://{closed}"), "username": "u"})
    );
    let (status, body) = call(
        &h.app,
        "POST",
        "/api/sessions/proxied/proxy/probe/connect",
        Some(json!({"timeout": 2000})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_schema("ProxyConnectResult", &body);
    assert_eq!(body["error"]["code"], "PROXY_CONNECTION_REFUSED");
}

#[tokio::test]
async fn timelock_and_capping_routes() {
    let h = open().await;
    for path in ["/api/sessions/nope/timelock", "/api/sessions/nope/capping"] {
        let (status, _) = call(&h.app, "GET", path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "default", "start": false})),
    )
    .await;
    // Not connected: WAHA's error for a session that is not ready.
    let (status, _) = call(&h.app, "GET", "/api/sessions/default/timelock", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[test]
fn restriction_shapes() {
    use crate::wa::sdk::{CappingStatus, NewChatMessageCapping, ReachoutTimelock};
    let mut t = ReachoutTimelock::default();
    t.is_active = Some(true);
    t.enforcement_type = Some("RESTRICT_ALL_COMPANIONS".into());
    t.time_enforcement_ends = Some("1784477333".into());
    let timelock = super::restrictions::timelock_data(&t);
    assert_schema("ReachoutTimelockData", &timelock);
    let mut c = NewChatMessageCapping::default();
    c.capping_status = Some(CappingStatus::from("CAPPED"));
    c.total_quota = Some(1000);
    c.used_quota = Some(1000);
    let capping = super::restrictions::capping_data(&c);
    assert_schema("MessageCappingData", &capping);

    let mut me = me().unwrap();
    me["reachoutTimelock"] = timelock.clone();
    me["messageCapping"] = capping.clone();
    assert_schema("MeInfo", &me);

    let payload = session::status_payload(
        "default",
        Status::Working,
        &[(Status::Working, 1), (Status::Working, 2)],
        Some(json!({"reachoutTimelock": timelock})),
    );
    assert_schema("WASessionStatusBody", &payload);
    assert_schema("WAHAWebhookSessionStatus", &env("session.status", payload));
}

#[tokio::test]
async fn working_is_reissued_with_restrictions() {
    let h = open().await;
    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "default", "start": false})),
    )
    .await;
    let s = h.waha.get("default").await.unwrap();
    let ends = chrono::Utc::now().timestamp() + 3600;
    let active = json!({"enforcementType": "RESTRICT_ALL_COMPANIONS", "isActive": true, "timeEnforcementEnds": ends});

    // Not WORKING: stored, no status.
    h.waha.update_timelock(&s, active.clone());
    assert_eq!(s.status_trail(), (vec![], None));

    h.waha.set_status(&s, Status::Working, None);
    assert_eq!(
        s.status_trail(),
        (
            vec![Status::Working],
            Some(json!({"reachoutTimelock": active}))
        )
    );
    // Same data again: collapsed.
    h.waha.set_status(&s, Status::Working, None);
    assert_eq!(s.status_trail().0.len(), 1);

    let capped = json!({"cappingStatus": "CAPPED", "totalQuota": 10, "usedQuota": 10, "cycleStart": null, "cycleEnd": null, "mvStatus": null, "oteStatus": null});
    h.waha.update_capping(&s, capped.clone());
    assert_eq!(
        s.status_trail(),
        (
            vec![Status::Working, Status::Working],
            Some(json!({"messageCapping": capped}))
        )
    );
    // A reconnect carries both.
    h.waha.set_status(&s, Status::Starting, None);
    h.waha.set_status(&s, Status::Working, None);
    assert_eq!(
        s.status_trail().1,
        Some(json!({"reachoutTimelock": active, "messageCapping": capped}))
    );

    let mut lifted = active.clone();
    lifted["isActive"] = false.into();
    h.waha.update_timelock(&s, lifted.clone());
    assert_eq!(
        s.status_trail().1,
        Some(json!({"reachoutTimelock": lifted}))
    );
}

#[tokio::test(start_paused = true)]
async fn timelock_expires_at_its_end() {
    let h = open().await;
    call(
        &h.app,
        "POST",
        "/api/sessions",
        Some(json!({"name": "default", "start": false})),
    )
    .await;
    let s = h.waha.get("default").await.unwrap();
    h.waha.set_status(&s, Status::Working, None);
    let ends = chrono::Utc::now().timestamp() + 60;
    let active =
        json!({"enforcementType": "DEFAULT", "isActive": true, "timeEnforcementEnds": ends});
    h.waha.update_timelock(&s, active.clone());
    tokio::time::sleep(std::time::Duration::from_secs(61)).await;
    let mut lifted = active;
    lifted["isActive"] = false.into();
    assert_eq!(
        s.status_trail().1,
        Some(json!({"reachoutTimelock": lifted}))
    );
}
