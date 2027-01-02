//! Device activity → WAHA session statuses and webhook events, following
//! the GOWS engine (`session.gows.core.ts`).

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    ids,
    message::{self, Source},
    polls, presence,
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

/// The account restrictions as WhatsApp Web reads them at launch; failures
/// (an account without capping) are only logged.
async fn fetch_restrictions(waha: Arc<Waha>, session: Arc<Session>) {
    let Some(client) = session.device.client() else {
        return;
    };
    match client.mex().fetch_reachout_timelock().await {
        Ok(t) => waha.update_timelock(&session, super::restrictions::timelock_data(&t)),
        Err(error) => {
            tracing::debug!(session = %session.name, %error, "reachout timelock fetch failed")
        }
    }
    match client.mex().fetch_new_chat_message_capping_info().await {
        Ok(c) => waha.update_capping(&session, super::restrictions::capping_data(&c)),
        Err(error) => {
            tracing::debug!(session = %session.name, %error, "message capping fetch failed")
        }
    }
}

fn failed(waha: &Waha, session: &Arc<Session>, reason: &str) {
    waha.set_status(session, Status::Failed, Some(json!({"reason": reason})));
}

fn on_event(waha: &Arc<Waha>, session: &Arc<Session>, event: &Event) {
    match event {
        Event::PairingQrCode(_) => waha.set_status(session, Status::ScanQrCode, None),
        Event::PairingQrCodesExhausted(_) => failed(waha, session, "QR codes exhausted"),
        Event::Connected(_) => {
            session.touch();
            waha.set_status(session, Status::Working, None);
            tokio::spawn(fetch_restrictions(waha.clone(), session.clone()));
        }
        Event::ReachoutTimelockUpdate(update) => {
            waha.update_timelock(session, super::restrictions::timelock_data(&update.state));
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
        Event::ConnectFailure(f) if !f.reason.should_reconnect() => {
            failed(waha, session, &format!("ConnectFailure: {f:?}"))
        }
        Event::Receipt(r) => on_receipt(waha, session, r),
        Event::Presence(p) => {
            let from = p.from.to_string();
            if from.ends_with("@g.us") || session.ignore().chat(&from) {
                return;
            }
            let entry = presence::Entry {
                participant: ids::to_cus(&from),
                kind: if matches!(
                    p.status,
                    crate::wa::sdk::wacore::types::presence::PresenceStatus::Available
                ) {
                    presence::Kind::Online
                } else {
                    presence::Kind::Offline
                },
                last_seen: p.last_seen.map(|t| t.as_secs()),
            };
            presence_update(waha, session, &from, entry);
        }
        Event::ChatPresence(p) => {
            let chat = p.source.chat.to_string();
            if session.ignore().chat(&chat) {
                return;
            }
            use crate::wa::sdk::wacore::types::presence::ChatActivity;
            let entry = presence::Entry {
                participant: ids::to_cus(&p.source.sender.to_string()),
                kind: match p.state {
                    ChatActivity::Typing => presence::Kind::Typing,
                    ChatActivity::RecordingAudio => presence::Kind::Recording,
                    _ => presence::Kind::Paused,
                },
                last_seen: None,
            };
            presence_update(waha, session, &chat, entry);
        }
        Event::IncomingCall(call) => on_call(waha, session, call),
        Event::GroupUpdate(update) => on_group(waha, session, update),
        Event::LabelEditUpdate(update) => {
            if let Some((event, payload)) = super::labels::edit_event(update) {
                waha.emit(session, event, payload);
            }
        }
        Event::LabelAssociationUpdate(update) => {
            if let Some((event, payload)) = super::labels::association_event(update) {
                waha.emit(session, event, payload);
            }
        }
        _ => {}
    }
}

/// `w:gp2` notifications → `group.v2.*` (GOWS `ToGroupV2*Event(s)`).
fn on_group(
    waha: &Arc<Waha>,
    session: &Arc<Session>,
    update: &crate::wa::sdk::wacore::types::events::GroupUpdate,
) {
    let chat = update.group_jid.to_string();
    if session.ignore().chat(&chat) {
        return;
    }
    let me = Me::of(session);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let derived = super::groups::derived(update, now_ms, |j| me.is(&j.to_string()));
    for (event, payload) in derived.events {
        waha.emit(session, event, payload);
    }
    if derived.joined
        && let Some(client) = session.device.client()
    {
        let (waha, session) = (waha.clone(), session.clone());
        let (group, data) = (
            update.group_jid.clone(),
            serde_json::to_value(update).unwrap_or(Value::Null),
        );
        tokio::spawn(async move {
            match client.groups().fetch_metadata(&group).await {
                Ok(meta) => waha.emit(
                    &session,
                    "group.v2.join",
                    super::groups::join_payload(&meta, now_ms, data),
                ),
                Err(error) => {
                    tracing::warn!(session = %session.name, %error, "group.v2.join: no group info")
                }
            }
        });
    }
}

fn presence_update(waha: &Waha, session: &Arc<Session>, chat: &str, entry: presence::Entry) {
    session.presences.record(chat, entry.clone());
    waha.emit(
        session,
        "presence.update",
        presence::chat_json(chat, &[entry]),
    );
}

/// A call stanza in plain values (GOWS `toCallData` input).
#[derive(Debug, Clone)]
pub struct CallInfo {
    pub id: String,
    pub from: String,
    pub group: Option<String>,
    pub timestamp: i64,
    pub is_video: bool,
    pub is_group: bool,
}

/// `CallData`.
pub fn call_payload(call: &CallInfo, data: Value) -> Value {
    json!({
        "id": call.id,
        "from": ids::to_cus(&call.from),
        "timestamp": call.timestamp,
        "isVideo": call.is_video,
        "isGroup": call.is_group,
        "_data": data,
    })
}

/// GOWS: offer / offer notice → `call.received`, accept → `call.accepted`,
/// reject and terminate (except when handled on another of our devices) →
/// `call.rejected`, once per call.
fn on_call(
    waha: &Waha,
    session: &Arc<Session>,
    call: &crate::wa::sdk::wacore::types::call::IncomingCall,
) {
    use crate::wa::sdk::wacore::types::call::CallAction;
    let (event, call_id, is_video, group) = match &call.action {
        CallAction::Offer {
            call_id,
            is_video,
            group_jid,
            ..
        } => {
            if call.is_call_ended() {
                return;
            }
            (
                "call.received",
                call_id,
                *is_video,
                group_jid.as_ref().map(|g| g.to_string()),
            )
        }
        CallAction::OfferNotice {
            call_id,
            is_video,
            is_group,
            ..
        } => (
            "call.received",
            call_id,
            *is_video,
            is_group.then(String::new),
        ),
        CallAction::Accept { call_id, .. } => ("call.accepted", call_id, false, None),
        CallAction::Reject { call_id, .. } => ("call.rejected", call_id, false, None),
        CallAction::Terminate {
            call_id, reason, ..
        } => {
            if matches!(
                reason.as_deref(),
                Some("accepted_elsewhere" | "rejected_elsewhere")
            ) {
                return;
            }
            ("call.rejected", call_id, false, None)
        }
        _ => return,
    };
    let from = call.from.to_string();
    let group_jid = group.clone().filter(|g| !g.is_empty());
    let watched = group_jid
        .as_deref()
        .is_some_and(|g| !session.ignore().chat(g))
        || !session.ignore().chat(&from);
    if !watched {
        return;
    }
    if event == "call.rejected" && !session.first_seen(format!("call.rejected|{call_id}")) {
        return;
    }
    let info = CallInfo {
        id: call_id.clone(),
        from,
        group: group_jid,
        timestamp: call
            .timestamp
            .map_or_else(crate::device::now, |t| t.as_secs()),
        is_video,
        is_group: group.is_some(),
    };
    let data = serde_json::to_value(call).unwrap_or(Value::Null);
    waha.emit(session, event, call_payload(&info, data));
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
    // A receipt from the other side is about our message: remember its ack
    // for the history endpoints.
    if let (Some(ack), false) = (ack_for_receipt(&receipt.kind), receipt.is_from_me) {
        for id in &receipt.message_ids {
            if session.acks.get(id).is_none_or(|old| old < ack) {
                session.acks.set(id, ack);
            }
        }
    }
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
    if !m.is_from_me {
        let chat = m.chat.to_string();
        if let Some(paused) = session.presences.message_from(&chat, &m.sender.to_string()) {
            waha.emit(
                session,
                "presence.update",
                presence::chat_json(&chat, &[paused]),
            );
        }
    }
    let source = source_of(&m, sent_by_api);
    let me = Me::of(session);
    for (event, payload) in derived_events(&m, source, &me) {
        if event == "group.v2.participants.tag" {
            session.tags.record(
                payload["group"]["id"].as_str().unwrap_or_default(),
                payload["participant"]["id"].as_str().unwrap_or_default(),
                payload["tag"].as_str().map(str::to_owned),
                payload["timestamp"].as_i64().unwrap_or_default(),
            );
        }
        waha.emit(session, event, payload);
    }
    if super::rsvp::is_response(&m.message) {
        let (waha, session, m) = (waha.clone(), session.clone(), m.clone());
        tokio::spawn(async move {
            super::rsvp::on_response(&waha, &session, &m, source, &me).await;
        });
        return;
    }
    if super::rsvp::creation(&m.message).is_some() {
        let (waha, session, m) = (waha.clone(), session.clone(), m.clone());
        tokio::spawn(async move { super::rsvp::remember(&waha, &session, &m).await });
    }
    let has_vote = msgx::unwrap(&m.message)
        .poll_update_message
        .as_option()
        .is_some();
    if has_vote || polls::creation(&m.message).is_some() {
        let (waha, session, m) = (waha.clone(), session.clone(), m.clone());
        tokio::spawn(async move {
            if has_vote {
                polls::on_vote(&waha, &session, &m, &me).await;
            } else {
                polls::remember(&waha, &session, &m).await;
            }
        });
        if has_vote {
            return;
        }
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
#[derive(Debug, Clone, Default)]
pub struct Me {
    pub pn: Option<String>,
    pub lid: Option<String>,
}

impl Me {
    pub fn of(session: &Session) -> Self {
        Self {
            pn: session.device.jid(),
            lid: session
                .device
                .client()
                .and_then(|c| c.lid())
                .map(|l| l.to_non_ad().to_string()),
        }
    }

    pub fn is(&self, jid: &str) -> bool {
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
            Some(Type::GroupMemberLabelChange) if is_group => {
                // The sender is the tagged member (GOWS `IsGroupMemberTagMessage`).
                if let Some(label) = pm.member_label.as_option() {
                    let id = ids::to_cus(&sender);
                    let pn = if m.sender.is_lid() {
                        m.sender_alt.as_ref().map(|j| ids::to_cus(&j.to_string()))
                    } else {
                        Some(id.clone())
                    };
                    out.push((
                        "group.v2.participants.tag",
                        json!({
                            "group": {"id": ids::to_cus(&chat)},
                            "participant": {"id": id, "pn": pn},
                            "tag": label.label.clone().filter(|l| !l.is_empty()),
                            "timestamp": m.timestamp,
                            "_data": message::wa_message(m, source)["_data"],
                        }),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// A message key turned to our side of the chat. The key is written from
/// the reactor's/voter's side: in a direct chat it may point at our own
/// JID/LID (the message is in `chat`, `fromMe` flipped); in a group its
/// `participant` may be us (then the message is ours). Ids built from it
/// match the ones we returned when sending (GOWS `fixPollCreationKey`).
pub struct OurKey {
    pub chat: String,
    pub id: String,
    pub from_me: bool,
    /// Author: us (PN) when `from_me`, else the participant or the chat.
    pub sender: String,
    pub is_group: bool,
}

impl OurKey {
    pub fn new(key: &proto::MessageKey, me: &Me, chat_of_event: &str) -> Self {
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
        let is_group = ids::has_participant(&chat);
        Self {
            chat,
            id: key.id.clone().unwrap_or_default(),
            from_me,
            sender,
            is_group,
        }
    }

    /// Serialized id (GOWS `buildMessageIdFromKey`).
    pub fn serialized(&self) -> String {
        ids::build_message_id(
            &self.chat,
            &self.id,
            self.from_me,
            self.is_group,
            &self.sender,
        )
    }

    /// `MessageDestination` (NOWEB `getDestination`: no `participant`).
    /// GOWS passes no own id there and writes `me`; ours is the real one.
    pub fn destination(&self, me: &Me) -> Value {
        let me_id = me
            .pn
            .as_deref()
            .map_or_else(|| "me".to_owned(), ids::to_cus);
        let (from, to) = if self.is_group {
            (ids::to_cus(&self.sender), ids::to_cus(&self.chat))
        } else if self.from_me {
            (me_id, ids::to_cus(&self.chat))
        } else {
            (ids::to_cus(&self.chat), me_id)
        };
        json!({
            "id": self.serialized(),
            "to": to,
            "from": from,
            "fromMe": self.from_me,
        })
    }
}

fn id_from_key(key: &proto::MessageKey, me: &Me, chat_of_event: &str) -> String {
    OurKey::new(key, me, chat_of_event).serialized()
}
