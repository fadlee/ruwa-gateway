//! Chat presence, newsletter, label, presence, and call webhook envelopes.

use serde_json::{Map, Value, json};

use super::{
    CALL_OFFER, CHAT_ARCHIVE, CHAT_PRESENCE, LABEL_ASSOCIATION, LABEL_EDIT, NEWSLETTER_JOINED,
    NEWSLETTER_LEFT, NEWSLETTER_MESSAGE, NEWSLETTER_MUTE, PRESENCE, Resolver,
    group::group_envelope, normalize, rfc3339, rfc3339_millis,
};
use crate::wa::{self, Jid};

/// Typing/recording state (GOWA `createChatPresencePayload`).
#[derive(Debug, Clone)]
pub struct ChatPresenceView {
    pub chat: Jid,
    pub sender: Jid,
    pub is_group: bool,
    /// `composing` or `paused`.
    pub state: &'static str,
    /// `""` or `"audio"`.
    pub media: &'static str,
}

pub async fn chat_presence_envelope<R: Resolver>(
    r: &R,
    c: &ChatPresenceView,
    device_id: &str,
    now: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    if c.sender.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(&c.sender).into());
    }
    p.insert(
        "from".into(),
        normalize(r, &c.sender).await.to_string().into(),
    );
    p.insert(
        "sender_display_name".into(),
        r.display_name(&c.sender, false, "").await.into(),
    );
    p.insert("chat_id".into(), wa::jid::non_ad_string(&c.chat).into());
    p.insert("state".into(), c.state.into());
    p.insert("media".into(), c.media.into());
    p.insert("is_group".into(), c.is_group.into());

    let mut env = Map::new();
    env.insert("event".into(), CHAT_PRESENCE.into());
    env.insert("timestamp".into(), rfc3339(now).into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    env.insert("payload".into(), Value::Object(p));
    env
}

/// One message entry of a newsletter live update.
#[derive(Debug, Clone, Default)]
pub struct LiveMessageView {
    pub server_id: u64,
    pub forwards_count: u64,
    pub reactions: Vec<(String, u64)>,
}

/// `newsletter.message` (GOWA `newsletterLiveUpdateBody`): live updates carry
/// counters only, so zero counts and empty reactions are left out.
pub fn newsletter_message_envelope(
    newsletter: &Jid,
    messages: &[LiveMessageView],
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let rows: Vec<Value> = messages
        .iter()
        .map(|m| {
            let mut v = Map::new();
            v.insert("server_id".into(), m.server_id.into());
            if m.forwards_count > 0 {
                v.insert("forwards_count".into(), m.forwards_count.into());
            }
            if !m.reactions.is_empty() {
                let counts: Map<String, Value> = m
                    .reactions
                    .iter()
                    .map(|(code, n)| (code.clone(), (*n).into()))
                    .collect();
                v.insert("reaction_counts".into(), Value::Object(counts));
            }
            Value::Object(v)
        })
        .collect();
    let payload = json!({ "newsletter_id": newsletter.to_string(), "messages": rows });
    group_envelope(NEWSLETTER_MESSAGE, device_id, ts, payload)
}

/// `newsletter.joined|left|mute` from a server-pushed GraphQL ("mex") update
/// (GOWA `event_newsletter.go`), sent for changes made here and on the phone.
/// `None` for every other mex update. Returns the event name and its envelope.
pub fn newsletter_change_envelope(
    update: &Value,
    device_id: &str,
    ts: i64,
) -> Option<(&'static str, Map<String, Value>)> {
    let data = &update["data"];
    let change = |key: &str| data.get(key).filter(|v| v.is_object());
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let (event, payload) = if let Some(c) = change("xwa2_notify_newsletter_on_join") {
        let mut p = Map::new();
        p.insert("newsletter_id".into(), text(&c["id"]).into());
        for key in ["name", "description"] {
            let value = text(&c["thread_metadata"][key]["text"]);
            if !value.is_empty() {
                p.insert(key.into(), value.into());
            }
        }
        (NEWSLETTER_JOINED, Value::Object(p))
    } else if let Some(c) = change("xwa2_notify_newsletter_on_leave") {
        let role = text(&c["role"]).to_lowercase();
        let payload = json!({ "newsletter_id": text(&c["id"]), "role": role });
        (NEWSLETTER_LEFT, payload)
    } else {
        // GOWA knows only `on_mute_change`; WhatsApp now reports a mute as a
        // changed user setting (seen live 2026-12-25). Muting the activity of
        // followers, for channel admins, is a setting of its own.
        let (id, mute) = if let Some(c) = change("xwa2_notify_newsletter_on_mute_change") {
            (&c["id"], &c["mute"])
        } else {
            let c = change("xwa2_notify_newsletter_on_user_setting_change")
                .filter(|c| c["setting"]["type"] == "MUTE_ADMIN_ACTIVITY")?;
            (&c["id"], &c["setting"]["value"])
        };
        let mute = text(mute).to_lowercase();
        let payload = json!({ "newsletter_id": text(id), "mute": mute });
        (NEWSLETTER_MUTE, payload)
    };
    Some((event, group_envelope(event, device_id, ts, payload)))
}

/// Fields of a label edit; only those WhatsApp sent are emitted.
#[derive(Debug, Clone, Default)]
pub struct LabelEditView {
    pub label_id: String,
    pub name: Option<String>,
    pub color: Option<i32>,
    pub predefined_id: Option<i32>,
    pub deleted: Option<bool>,
    pub order_index: Option<i32>,
    pub is_active: Option<bool>,
    /// Proto enum name, e.g. `CUSTOM`.
    pub kind: Option<String>,
    pub is_immutable: Option<bool>,
    pub mute_end_time_ms: Option<i64>,
}

/// `label.edit` (GOWA `buildLabelAppStatePayload`).
pub fn label_edit_envelope(v: &LabelEditView, device_id: &str, ts: i64) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("label_id".into(), v.label_id.clone().into());
    let mut put = |k: &str, val: Option<Value>| {
        if let Some(val) = val {
            p.insert(k.into(), val);
        }
    };
    put("name", v.name.clone().map(Into::into));
    put("color", v.color.map(Into::into));
    put("predefined_id", v.predefined_id.map(Into::into));
    put("deleted", v.deleted.map(Into::into));
    put("order_index", v.order_index.map(Into::into));
    put("is_active", v.is_active.map(Into::into));
    put("type", v.kind.clone().map(Into::into));
    put("is_immutable", v.is_immutable.map(Into::into));
    put("mute_end_time_ms", v.mute_end_time_ms.map(Into::into));
    group_envelope(LABEL_EDIT, device_id, ts, Value::Object(p))
}

/// `label.association` for a chat; the chat LID is kept in `chat_lid` and
/// `chat_id` is normalised to the phone number when known.
pub async fn label_association_envelope<R: Resolver>(
    r: &R,
    label_id: &str,
    labeled: bool,
    chat: &Jid,
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("label_id".into(), label_id.into());
    p.insert("labeled".into(), labeled.into());
    let chat = chat.to_non_ad();
    if chat.is_lid() {
        p.insert("chat_lid".into(), chat.to_string().into());
    }
    p.insert(
        "chat_id".into(),
        normalize(r, &chat).await.to_string().into(),
    );
    group_envelope(LABEL_ASSOCIATION, device_id, ts, Value::Object(p))
}

/// `chat.archive` (GOWA v10.11.0 `Chat Archive Events`).
pub async fn chat_archive_envelope<R: Resolver>(
    r: &R,
    chat: &Jid,
    archived: bool,
    from_full_sync: bool,
    device_id: &str,
    ts_millis: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    let chat = chat.to_non_ad();
    if chat.is_lid() {
        p.insert("chat_lid".into(), chat.to_string().into());
    }
    p.insert(
        "chat_id".into(),
        normalize(r, &chat).await.to_string().into(),
    );
    p.insert("archived".into(), archived.into());
    p.insert("from_full_sync".into(), from_full_sync.into());

    let mut env = Map::new();
    env.insert("event".into(), CHAT_ARCHIVE.into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    env.insert("timestamp".into(), rfc3339_millis(ts_millis).into());
    env.insert("payload".into(), Value::Object(p));
    env
}

/// `last_seen` is omitted when unknown (hidden by the contact).
/// Online/offline of a subscribed contact (GOWA `createPresencePayload`).
pub async fn presence_envelope<R: Resolver>(
    r: &R,
    from: &Jid,
    available: bool,
    last_seen: Option<i64>,
    device_id: &str,
    now: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    if from.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(from).into());
    }
    p.insert("from".into(), normalize(r, from).await.to_string().into());
    p.insert(
        "state".into(),
        if available {
            "available"
        } else {
            "unavailable"
        }
        .into(),
    );
    if let Some(seen) = last_seen {
        p.insert("last_seen".into(), rfc3339(seen).into());
    }
    group_envelope(PRESENCE, device_id, now, Value::Object(p))
}

/// Incoming call (GOWA `createCallOfferPayload`).
#[derive(Debug, Clone)]
pub struct CallOfferView {
    pub call_id: String,
    pub from: Jid,
    pub auto_rejected: bool,
    pub is_call_ended: bool,
    pub terminate_reason: String,
    pub platform: String,
    pub version: String,
    pub group: Option<Jid>,
}

pub async fn call_offer_envelope<R: Resolver>(
    r: &R,
    c: &CallOfferView,
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("call_id".into(), c.call_id.clone().into());
    if c.from.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(&c.from).into());
    }
    p.insert(
        "from".into(),
        normalize(r, &c.from).await.to_string().into(),
    );
    p.insert(
        "sender_display_name".into(),
        r.display_name(&c.from, false, "").await.into(),
    );
    p.insert("auto_rejected".into(), c.auto_rejected.into());
    if c.is_call_ended {
        p.insert("is_call_ended".into(), true.into());
        if !c.terminate_reason.is_empty() {
            p.insert("terminate_reason".into(), c.terminate_reason.clone().into());
        }
    }
    if !c.platform.is_empty() {
        p.insert("remote_platform".into(), c.platform.clone().into());
    }
    if !c.version.is_empty() {
        p.insert("remote_version".into(), c.version.clone().into());
    }
    if let Some(group) = &c.group {
        p.insert("group_jid".into(), wa::jid::non_ad_string(group).into());
    }
    group_envelope(CALL_OFFER, device_id, ts, Value::Object(p))
}

/// `call.accept`, `call.reject`, `call.terminate` (GOWA v10).
#[derive(Debug, Clone)]
pub struct CallStateView {
    pub call_id: String,
    pub from: Jid,
    pub by: Option<Jid>,
    pub reason: String,
    pub group: Option<Jid>,
}

pub async fn call_state_envelope<R: Resolver>(
    r: &R,
    event: &str,
    c: &CallStateView,
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("call_id".into(), c.call_id.clone().into());
    if c.from.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(&c.from).into());
    }
    p.insert(
        "from".into(),
        normalize(r, &c.from).await.to_string().into(),
    );
    if let Some(by) = &c.by {
        p.insert("by".into(), normalize(r, by).await.to_string().into());
    }
    if !c.reason.is_empty() {
        p.insert("reason".into(), c.reason.clone().into());
    }
    if let Some(group) = &c.group {
        p.insert("group_jid".into(), wa::jid::non_ad_string(group).into());
    }
    group_envelope(event, device_id, ts, Value::Object(p))
}
