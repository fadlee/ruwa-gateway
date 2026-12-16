//! Device activity → WAHA session statuses and webhook events, following
//! the GOWS engine (`session.gows.core.ts`).

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    ids,
    message::{self, Source},
    session::{Session, Status, Waha},
};
use crate::{
    device::{Observation, Observed},
    events::IncomingMessage,
    wa::{message as msgx, proto, sdk::prelude::Event},
};

pub async fn run(waha: Arc<Waha>, mut rx: mpsc::UnboundedReceiver<Observation>) {
    while let Some(Observation { device, what }) = rx.recv().await {
        let Some(session) = waha.get(device.id()).await else {
            continue;
        };
        match what {
            Observed::Started => waha.set_status(&session, Status::Starting, None),
            Observed::Stopped => {
                if session.status() != Status::Failed {
                    waha.set_status(&session, Status::Stopped, None);
                }
            }
            Observed::Event(event) => on_event(&waha, &session, &event),
            Observed::Message {
                message,
                sent_by_api,
            } => on_message(&waha, &session, message, sent_by_api),
        }
    }
}

fn failed(waha: &Waha, session: &Arc<Session>, reason: &str) {
    waha.set_status(session, Status::Failed, Some(json!({"reason": reason})));
}

fn on_event(waha: &Waha, session: &Arc<Session>, event: &Event) {
    match event {
        Event::PairingQrCode(_) => waha.set_status(session, Status::ScanQrCode, None),
        Event::PairingQrCodesExhausted(_) => failed(waha, session, "QR codes exhausted"),
        Event::Connected(_) => {
            session.touch();
            waha.set_status(session, Status::Working, None);
        }
        Event::Disconnected(_) => {
            if matches!(session.status(), Status::Working) {
                waha.set_status(session, Status::Starting, None);
            }
        }
        Event::LoggedOut(out) => {
            if !session
                .device
                .local_logout
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                failed(waha, session, &format!("LoggedOut: {:?}", out.reason));
            }
        }
        Event::TemporaryBan(ban) => failed(waha, session, &format!("TemporaryBan: {ban:?}")),
        Event::StreamReplaced(_) => failed(waha, session, "StreamReplaced"),
        Event::ClientOutdated(_) => failed(waha, session, "ClientOutdated"),
        Event::ConnectFailure(f) => failed(waha, session, &format!("ConnectFailure: {f:?}")),
        Event::Receipt(r) => on_receipt(waha, session, r),
        _ => {}
    }
}

/// GOWS `receiptToMessageAck` for one SDK receipt.
fn on_receipt(
    waha: &Waha,
    session: &Arc<Session>,
    r: &crate::wa::sdk::wacore::types::events::Receipt,
) {
    let chat = r.source.chat.to_string();
    if session.ignore().chat(&chat) {
        return;
    }
    let receipt = ReceiptInfo {
        chat,
        sender: r.source.sender.to_string(),
        is_from_me: r.source.is_from_me,
        is_group: r.source.is_group,
        message_ids: r.message_ids.iter().map(|i| i.to_string()).collect(),
        kind: r.r#type.as_wire_str().to_owned(),
        timestamp: r.timestamp.as_secs(),
    };
    let me = session.device.jid().unwrap_or_default();
    for (event, payload) in ack_payloads(&receipt, &me) {
        let key = format!(
            "{event}|{}-{}-{}",
            payload["id"].as_str().unwrap_or_default(),
            payload["ack"],
            payload["participant"]
        );
        if session.first_seen(key) {
            waha.emit(session, event, payload);
        }
    }
}

/// A receipt in plain values.
#[derive(Debug, Clone)]
pub struct ReceiptInfo {
    pub chat: String,
    pub sender: String,
    pub is_from_me: bool,
    pub is_group: bool,
    pub message_ids: Vec<String>,
    /// Wire type (`delivery`, `read`, `played`, ...).
    pub kind: String,
    pub timestamp: i64,
}

/// `message.ack` (contacts) / `message.ack.group` payloads, one per id;
/// receipt types WAHA does not report give none.
pub fn ack_payloads(r: &ReceiptInfo, me: &str) -> Vec<(&'static str, Value)> {
    let Some(ack) = ack_for_receipt(&r.kind) else {
        return Vec::new();
    };
    let is_group = ids::has_participant(&r.chat);
    let event = if r.chat.ends_with("@g.us") {
        "message.ack.group"
    } else {
        "message.ack"
    };
    let participant = is_group.then(|| ids::to_cus(&r.sender));
    // The receipt is about a message sent by the other side of the flag;
    // in groups it is (almost always) ours.
    let from_me = !r.is_from_me;
    let message_sender = if from_me { me } else { r.sender.as_str() };
    r.message_ids
        .iter()
        .map(|id| {
            (
                event,
                json!({
                    "id": ids::build_message_id(&r.chat, id, from_me, is_group, message_sender),
                    "from": ids::to_cus(&r.chat),
                    "to": participant,
                    "participant": participant,
                    "fromMe": from_me,
                    "ack": ack,
                    "ackName": message::ack_name(ack),
                    "_data": {
                        "Chat": r.chat,
                        "Sender": r.sender,
                        "IsFromMe": r.is_from_me,
                        "IsGroup": r.is_group,
                        "MessageIDs": r.message_ids,
                        "Timestamp": crate::events::rfc3339(r.timestamp),
                        "Type": r.kind,
                    },
                }),
            )
        })
        .collect()
}

pub fn ack_for_receipt(wire: &str) -> Option<i64> {
    match wire {
        "" | "delivery" | "inactive" | "active" => Some(message::ACK_DEVICE),
        "server-error" => Some(message::ACK_ERROR),
        "read" => Some(message::ACK_READ),
        "played" => Some(message::ACK_PLAYED),
        _ => None,
    }
}

fn source_of(m: &IncomingMessage, sent_by_api: bool) -> Source {
    if m.is_from_me && sent_by_api {
        Source::Api
    } else {
        Source::App
    }
}

fn on_message(
    waha: &Arc<Waha>,
    session: &Arc<Session>,
    m: Arc<IncomingMessage>,
    sent_by_api: bool,
) {
    session.touch();
    if session.ignore().chat(&m.chat.to_string()) {
        return;
    }
    let source = source_of(&m, sent_by_api);
    let me = Me {
        pn: session.device.jid(),
        lid: session
            .device
            .client()
            .and_then(|c| c.lid())
            .map(|l| l.to_non_ad().to_string()),
    };
    for (event, payload) in derived_events(&m, source, &me) {
        waha.emit(session, event, payload);
    }
    if !message::is_regular(&m.message) {
        return;
    }
    // WAHA `DistinctMessages`: the same message may arrive twice (LID and
    // PN chat), so dedupe on the WhatsApp id.
    if !session.first_seen(format!("msg|{}_{}", m.is_from_me, m.id)) {
        return;
    }
    let waha = waha.clone();
    let session = session.clone();
    tokio::spawn(async move {
        let mut wa = message::wa_message(&m, source);
        let has_media = wa.get("hasMedia").and_then(Value::as_bool) == Some(true);
        if has_media
            && waha.settings.download_media
            && let Some(client) = session.device.client()
        {
            let id = wa
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if let Some(media) = message::download_media(
                &client,
                &m.message,
                &id,
                &session.name,
                &waha.settings.files_dir,
                &waha.settings.base_url,
            )
            .await
            {
                wa.insert(
                    "mediaUrl".into(),
                    media.get("url").cloned().unwrap_or(Value::Null),
                );
                wa.insert("media".into(), media);
            }
        }
        let payload = Value::Object(wa);
        if !m.is_from_me {
            waha.emit(&session, "message", payload.clone());
        }
        waha.emit(&session, "message.any", payload);
    });
}

/// `message.reaction`, `message.revoked`, `message.edited` for one message.
/// Our own account, to recognise keys that point at us.
#[derive(Default)]
pub struct Me {
    pub pn: Option<String>,
    pub lid: Option<String>,
}

impl Me {
    fn is(&self, jid: &str) -> bool {
        let jid = ids::to_cus(jid);
        [&self.pn, &self.lid]
            .into_iter()
            .flatten()
            .any(|own| ids::to_cus(own) == jid)
    }
}

pub fn derived_events(m: &IncomingMessage, source: Source, me: &Me) -> Vec<(&'static str, Value)> {
    let base = msgx::unwrap(&m.message);
    let chat = m.chat.to_string();
    let sender = m.sender.to_string();
    let is_group = ids::has_participant(&chat);
    let participant = is_group.then(|| ids::to_cus(&sender));
    let mut out = Vec::new();

    if let Some(reaction) = base.reaction_message.as_option() {
        let key = reaction.key.as_option();
        out.push((
            "message.reaction",
            json!({
                "id": ids::build_message_id(&chat, &m.id, m.is_from_me, is_group, &sender),
                "timestamp": m.timestamp,
                "from": ids::to_cus(&chat),
                "fromMe": m.is_from_me,
                "source": source.as_str(),
                "to": participant,
                "participant": participant,
                "reaction": {
                    "text": reaction.text.clone().unwrap_or_default(),
                    "messageId": key.map(|k| id_from_key(k, me, &chat)),
                },
            }),
        ));
    }

    if let Some(pm) = base.protocol_message.as_option() {
        use proto::message::protocol_message::Type;
        match pm.r#type {
            Some(Type::Revoke) if pm.key.as_option().is_some() => {
                out.push((
                    "message.revoked",
                    json!({
                        "after": Value::Object(message::wa_message(m, source)),
                        "before": Value::Null,
                        "revokedMessageId": pm.key.as_option().and_then(|k| k.id.clone()),
                    }),
                ));
            }
            Some(Type::MessageEdit) if pm.edited_message.as_option().is_some() => {
                let mut wa = message::wa_message(m, source);
                let body = pm
                    .edited_message
                    .as_option()
                    .and_then(message::body)
                    .unwrap_or_default();
                wa.insert("body".into(), body.into());
                wa.insert(
                    "editedMessageId".into(),
                    pm.key.as_option().and_then(|k| k.id.clone()).into(),
                );
                out.push(("message.edited", Value::Object(wa)));
            }
            _ => {}
        }
    }
    out
}

/// GOWS `buildMessageIdFromKey`, from our side of the chat. The key is
/// written from the reactor's side: in a direct chat it may point at our own
/// JID/LID (the message is in `chat`, `fromMe` flipped); in a group its
/// `participant` may be us (then the message is ours). The id then matches
/// the one we returned when sending.
fn id_from_key(key: &proto::MessageKey, me: &Me, chat_of_event: &str) -> String {
    let mut chat = key.remote_jid.clone().unwrap_or_default();
    let mut from_me = key.from_me.unwrap_or(false);
    if !ids::has_participant(chat_of_event)
        && !chat.is_empty()
        && ids::to_cus(&chat) != ids::to_cus(chat_of_event)
    {
        chat = chat_of_event.to_owned();
        from_me = !from_me;
    }
    if !from_me && key.participant.as_deref().is_some_and(|p| me.is(p)) {
        from_me = true;
    }
    let sender = if from_me {
        me.pn.clone().unwrap_or_default()
    } else {
        key.participant
            .clone()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| chat.clone())
    };
    let is_group = chat.ends_with("@g.us");
    ids::build_message_id(
        &chat,
        key.id.as_deref().unwrap_or_default(),
        from_me,
        is_group,
        &sender,
    )
}
