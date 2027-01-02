//! Event pump: whatsapp-rust events → slot state + GOWA webhooks.

mod auto;
mod repeat;
mod resolver;

pub(super) use repeat::Handled;
pub use resolver::ClientResolver;

use self::auto::{auto_mark_read, auto_reply};

use std::{
    path::PathBuf,
    sync::{Arc, Weak, atomic::Ordering},
};

use serde_json::Value;
use tokio::sync::mpsc;

use super::{
    hub::Hub,
    ingest,
    instance::{DeviceInstance, PairCode, QrCode},
};
use crate::{
    events::{self, IncomingMessage, ReceiptView},
    wa::{
        Jid, Server,
        sdk::prelude::{Client, Event, EventHandler, EventInterest, EventKind, InboundMessage},
    },
    webhook::Dispatcher,
};

pub(crate) struct Job {
    pub device: Arc<DeviceInstance>,
    pub kind: JobKind,
}

pub(crate) enum JobKind {
    /// An event from the device's `Bot`.
    Event(Arc<Event>),
    /// A message this process sent (`WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`).
    Sent(Box<IncomingMessage>),
}

/// Registered on each `Bot`; forwards the events we care about.
pub(super) struct Relay {
    device: Weak<DeviceInstance>,
    tx: mpsc::UnboundedSender<Job>,
}

impl Relay {
    pub fn new(device: Weak<DeviceInstance>, tx: mpsc::UnboundedSender<Job>) -> Self {
        Self { device, tx }
    }
}

const KINDS: &[EventKind] = &[
    EventKind::PairingQrCode,
    EventKind::PairingQrCodesExhausted,
    EventKind::PairingCode,
    EventKind::PairingCodeError,
    EventKind::PairSuccess,
    EventKind::PairError,
    EventKind::Connected,
    EventKind::Disconnected,
    EventKind::LoggedOut,
    EventKind::Messages,
    EventKind::Receipt,
    EventKind::ChatPresence,
    EventKind::TemporaryBan,
    EventKind::StreamReplaced,
    EventKind::ConnectFailure,
    EventKind::ClientOutdated,
    EventKind::HistorySync,
    EventKind::ArchiveUpdate,
    EventKind::ContactUpdate,
    EventKind::GroupUpdate,
    EventKind::PictureUpdate,
    // Raw stanzas: the only place a group change is still in one piece.
    EventKind::Notification,
    EventKind::IncomingCall,
    EventKind::Presence,
    EventKind::DeleteMessageForMeUpdate,
    EventKind::LabelEditUpdate,
    EventKind::LabelAssociationUpdate,
    EventKind::ReachoutTimelockUpdate,
    EventKind::ServerAck,
    EventKind::NewsletterLiveUpdate,
    EventKind::MexNotification,
];

impl EventHandler for Relay {
    fn handle_event(&self, event: Arc<Event>) {
        if let Some(device) = self.device.upgrade() {
            let _ = self.tx.send(device.job(event));
        }
    }

    fn interest(&self) -> EventInterest {
        EventInterest::of(KINDS)
    }
}

#[derive(Debug, Clone)]
pub(super) struct MediaSettings {
    pub dir: PathBuf,
    pub auto_download: bool,
    /// `WHATSAPP_IGNORE_STATUS_MEDIA`.
    pub ignore_status_media: bool,
    /// `WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS`.
    pub all_device_receipts: bool,
    pub auto_reject_call: bool,
    /// `WHATSAPP_AUTO_MARK_READ`.
    pub auto_mark_read: bool,
    /// `WHATSAPP_AUTO_REPLY` text; empty disables it.
    pub auto_reply: String,
    pub presence_on_connect: String,
    /// `WHATSAPP_WEBHOOK_INCLUDE_RAW`.
    pub include_raw: bool,
}

/// GOWA `createWebhookEvent`: `raw` goes on message events only.
fn wants_raw(media: &MediaSettings, event: &str) -> bool {
    media.include_raw
        && [
            events::MESSAGE,
            events::MESSAGE_REACTION,
            events::MESSAGE_REVOKED,
            events::MESSAGE_EDITED,
        ]
        .contains(&event)
}

pub(super) async fn run(
    mut rx: mpsc::UnboundedReceiver<Job>,
    webhook: Dispatcher,
    media: MediaSettings,
    hub: Hub,
    call_logs: crate::storage::call_log::CallLogStore,
    voip: crate::usecase::voip::VoipManager,
    observer: Option<super::Observer>,
) {
    while let Some(Job { device, kind }) = rx.recv().await {
        match kind {
            JobKind::Event(event) => {
                handle(&device, &event, &webhook, &media, &hub, &call_logs, &voip).await;
                if observer.is_some() {
                    device.notify(super::Observed::Event(event));
                }
            }
            JobKind::Sent(m) => {
                if webhook.enabled() {
                    sent_message(&device, &m, &webhook, &media).await;
                }
                device.notify(super::Observed::Message {
                    message: Arc::from(m),
                    sent_by_api: true,
                });
            }
        }
    }
}

/// `message` webhook for a message sent through the API. WhatsApp does not
/// echo those back (only phone-sent ones arrive as `is_from_me` events), so
/// the payload is built from what was sent, the same way.
async fn sent_message(
    device: &Arc<DeviceInstance>,
    m: &IncomingMessage,
    webhook: &Dispatcher,
    media: &MediaSettings,
) {
    let Some(client) = device.client() else {
        return;
    };
    let resolver = ClientResolver::new(client, media.clone(), device);
    let (name, mut payload) = events::message_payload(&resolver, m).await;
    if wants_raw(media, name) {
        let info =
            crate::wa::raw::sent_info_json(&m.chat, &m.sender, &m.id, &m.push_name, m.timestamp);
        payload.insert("raw".into(), crate::wa::raw::raw_payload(info, &m.message));
    }
    let mut env = events::envelope(name, &device.jid().unwrap_or_default(), payload);
    add_session_id(device, &mut env);
    webhook.send(name, env, &device.webhook());
}

async fn handle(
    device: &Arc<DeviceInstance>,
    event_arc: &Arc<Event>,
    webhook: &Dispatcher,
    media: &MediaSettings,
    hub: &Hub,
    call_logs: &crate::storage::call_log::CallLogStore,
    voip: &crate::usecase::voip::VoipManager,
) {
    match &**event_arc {
        Event::PairingQrCode(qr) => {
            device.qr.send_replace(Some(QrCode {
                code: qr.code.clone(),
                timeout: qr.timeout,
            }));
            let now = super::now();
            let seq = events::next_device_sequence();
            let payload =
                events::qr_payload("code", seq, Some(&qr.code), Some(qr.timeout.as_secs()), now);
            let env = events::device_envelope(events::DEVICE_QR, device.id(), None, payload, now);
            webhook.send(events::DEVICE_QR, env, &device.webhook());
        }
        Event::PairingQrCodesExhausted(_) => {
            tracing::info!(device = %device.id(), "QR codes exhausted; stopping until next login");
            let now = super::now();
            let seq = events::next_device_sequence();
            let payload = events::qr_payload("timeout", seq, None, None, now);
            let env = events::device_envelope(events::DEVICE_QR, device.id(), None, payload, now);
            webhook.send(events::DEVICE_QR, env, &device.webhook());
            let device = device.clone();
            tokio::spawn(async move {
                if !device.is_logged_in() {
                    device.stop().await;
                }
            });
        }
        Event::PairingCode(pc) => {
            device
                .pair
                .send_replace(Some(PairCode::Code(pc.code.clone())));
        }
        Event::PairingCodeError(e) => {
            device
                .pair
                .send_replace(Some(PairCode::Error(format!("{e:?}"))));
        }
        Event::PairSuccess(ok) => {
            tracing::info!(device = %device.id(), jid = %ok.id, "paired");
            let jid_str = ok.id.to_non_ad().to_string();
            device.set_jid(Some(jid_str.clone())).await;
            device
                .set_business(super::business_account(&ok.platform, &ok.business_name))
                .await;
            // A fresh link gets every contact with its first sync.
            super::backfill::mark_contacts_resynced(device.dir());
            hub.publish(
                "LOGIN_SUCCESS",
                format!("Successfully pair with {}", ok.id),
                serde_json::Value::Null,
            );
            let lid = device
                .client()
                .and_then(|c| c.lid())
                .map(|l| l.to_non_ad().to_string());
            let mut paired = events::paired_payload(
                &jid_str,
                lid.as_deref(),
                (!ok.platform.is_empty()).then_some(ok.platform.as_str()),
                (!ok.business_name.is_empty()).then_some(ok.business_name.as_str()),
            );
            paired["sequence"] = events::next_device_sequence().into();
            let env = events::device_envelope(
                events::DEVICE_PAIRED,
                device.id(),
                Some(&jid_str),
                paired,
                super::now(),
            );
            webhook.send(events::DEVICE_PAIRED, env, &device.webhook());
        }
        Event::PairError(e) => {
            tracing::warn!(device = %device.id(), error = %e.error, "pairing failed");
            let now = super::now();
            let seq = events::next_device_sequence();
            let payload = events::qr_payload("error", seq, None, None, now);
            let env = events::device_envelope(events::DEVICE_QR, device.id(), None, payload, now);
            webhook.send(events::DEVICE_QR, env, &device.webhook());
        }
        Event::Connected(_) => {
            device.live_updates.renew_all();
            super::presence::send_on_connect(device, &media.presence_on_connect).await;
            if let Some(pn) = device.client().and_then(|c| c.pn()) {
                let jid = pn.to_non_ad().to_string();
                if device.jid().as_deref() != Some(jid.as_str()) {
                    device.set_jid(Some(jid)).await;
                }
            }
            tracing::info!(device = %device.id(), "connected");
            let env = events::device_envelope(
                events::DEVICE_CONNECTED,
                device.id(),
                device.jid().as_deref(),
                serde_json::json!({}),
                super::now(),
            );
            webhook.send(events::DEVICE_CONNECTED, env, &device.webhook());
            super::backfill::resync_contacts(device);
            super::backfill::kick_group_names(device);
        }
        Event::Disconnected(d) => {
            tracing::info!(device = %device.id(), reason = ?d.reason, "disconnected");
            voip.clear_device(device.id());
            if !device.local_logout.load(Ordering::SeqCst) {
                let payload = events::disconnected_payload("connection_lost", device.has_session());
                send_disconnected(device, webhook, payload);
            }
        }
        Event::LoggedOut(out) => {
            voip.clear_device(device.id());
            if device.local_logout.load(Ordering::SeqCst) {
                return;
            }
            tracing::warn!(device = %device.id(), reason = ?out.reason, "logged out remotely");
            let env = events::device_envelope(
                events::DEVICE_LOGGED_OUT,
                device.id(),
                device.jid().as_deref(),
                events::logged_out_payload(out.reason.code(), out.on_connect),
                super::now(),
            );
            webhook.send(events::DEVICE_LOGGED_OUT, env, &device.webhook());
            let code = out.reason.code();
            hub.publish(
                "DEVICE_LOGGED_OUT",
                "Device logged out (slot kept)",
                serde_json::json!({
                    "device_id": device.id(),
                    "reason": format!("{code}: {}", events::connect_failure_reason(code)),
                }),
            );
            let device = device.clone();
            tokio::spawn(async move { device.wipe_session().await });
        }
        Event::Messages(batch) => {
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client.clone(), media.clone(), device);
            let own = own_jid(&client);
            for inbound in batch.messages.iter() {
                let m = incoming(inbound);
                if m.chat.server == Server::Group {
                    super::backfill::note_group_seen(device, &m.chat);
                }
                // Store first, like GOWA, so replies to it resolve at once.
                let removed_reaction = ingest::store_incoming(
                    device.chats(),
                    &resolver,
                    &device.storage_partition(),
                    own.as_ref(),
                    &m,
                )
                .await
                .unwrap_or_else(|error| {
                    tracing::error!(device = %device.id(), id = %m.id, %error, "failed to store incoming message");
                    None
                });
                let repeat = repeat::is_repeat(&device.handled, &resolver, &m).await;
                if repeat {
                    tracing::debug!(device = %device.id(), id = %m.id, "second copy of a message, not forwarded");
                } else {
                    auto_mark_read(&client, media, &m).await;
                    auto_reply(device, &client, media, &m).await;
                }
                if webhook.enabled() && !repeat {
                    let (name, mut payload) = events::message_payload(&resolver, &m).await;
                    if let Some(emoji) = removed_reaction {
                        payload.insert("removed_reaction".into(), emoji.into());
                    }
                    if wants_raw(media, name) {
                        let info = crate::wa::raw::info_json(&inbound.info);
                        payload.insert(
                            "raw".into(),
                            crate::wa::raw::raw_payload(info, &inbound.message),
                        );
                    }
                    let mut env =
                        events::envelope(name, &device.jid().unwrap_or_default(), payload);
                    add_session_id(device, &mut env);
                    webhook.send(name, env, &device.webhook());
                }
                device.notify(super::Observed::Message {
                    message: Arc::new(m),
                    sent_by_api: false,
                });
            }
        }
        Event::Receipt(r) => {
            let view = ReceiptView {
                chat: r.source.chat.clone(),
                sender: r.source.sender.clone(),
                is_from_me: r.source.is_from_me,
                message_ids: r.message_ids.iter().map(|id| id.to_string()).collect(),
                receipt_type: r.r#type.as_wire_str().to_owned(),
                timestamp: r.timestamp.as_secs(),
            };
            if !events::should_forward_receipt(&view, media.all_device_receipts) {
                return;
            }
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let mut env =
                events::receipt_envelope(&resolver, &view, &device.jid().unwrap_or_default()).await;
            add_session_id(device, &mut env);
            webhook.send(events::MESSAGE_ACK, env, &device.webhook());
        }
        Event::ChatPresence(cp) => {
            use crate::wa::sdk::wacore::types::presence::ChatActivity;
            let (state, media_kind) = match cp.state {
                ChatActivity::Typing => ("composing", ""),
                ChatActivity::RecordingAudio => ("composing", "audio"),
                _ => ("paused", ""),
            };
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let view = events::ChatPresenceView {
                chat: cp.source.chat.clone(),
                sender: cp.source.sender.clone(),
                is_group: cp.source.is_group,
                state,
                media: media_kind,
            };
            let mut env = events::chat_presence_envelope(
                &resolver,
                &view,
                &device.jid().unwrap_or_default(),
                super::now(),
            )
            .await;
            add_session_id(device, &mut env);
            webhook.send(events::CHAT_PRESENCE, env, &device.webhook());
        }
        Event::TemporaryBan(ban) => {
            tracing::warn!(device = %device.id(), code = ban.code.code(), "temporarily banned");
            pause_blasts(
                device,
                "WhatsApp temporarily banned the account. Check the account before resuming.",
            )
            .await;
            let env = events::device_envelope(
                events::DEVICE_TEMPORARY_BAN,
                device.id(),
                device.jid().as_deref(),
                events::temporary_ban_payload(
                    ban.code.code(),
                    ban.expire.as_secs() as i64,
                    super::now(),
                ),
                super::now(),
            );
            let payload = env.get("payload").cloned().unwrap_or_default();
            webhook.send(events::DEVICE_TEMPORARY_BAN, env, &device.webhook());
            let mut result = payload;
            result["device_id"] = device.id().into();
            hub.publish(
                "DEVICE_TEMPORARY_BAN",
                format!(
                    "{}: {}",
                    ban.code.code(),
                    events::temp_ban_reason(ban.code.code())
                ),
                result,
            );
        }
        Event::HistorySync(sync) => {
            let Some(client) = device.client() else {
                return;
            };
            // Inflate + decode off the runtime; the result is cached in the event.
            let job = event_arc.clone();
            let decoded = tokio::task::spawn_blocking(
                move || matches!(&*job, Event::HistorySync(s) if s.get().is_some()),
            )
            .await
            .unwrap_or(false);
            let Some(data) = sync.get().filter(|_| decoded) else {
                tracing::warn!(device = %device.id(), "could not decode history sync");
                return;
            };
            tracing::info!(
                device = %device.id(),
                sync_type = sync.sync_type(),
                conversations = data.conversations.len(),
                "storing history sync"
            );
            let resolver = ClientResolver::new(client.clone(), media.clone(), device);
            if let Err(error) = ingest::store_history(
                device.chats(),
                &resolver,
                &device.storage_partition(),
                own_jid(&client).as_ref(),
                data,
            )
            .await
            {
                tracing::error!(device = %device.id(), %error, "failed to store history sync");
            }
            super::backfill::kick_group_names(device);
        }
        Event::ArchiveUpdate(update) => {
            let (Some(client), Some(archived)) = (device.client(), update.action.archived) else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            if let Err(error) = ingest::store_archive(
                device.chats(),
                &resolver,
                &device.storage_partition(),
                &update.jid,
                archived,
            )
            .await
            {
                tracing::warn!(device = %device.id(), %error, "failed to update archive state");
            }
            let ts_millis = update
                .action_timestamp
                .map_or_else(|| chrono::Utc::now().timestamp_millis(), |t| t.as_millis());
            let mut env = events::chat_archive_envelope(
                &resolver,
                &update.jid,
                archived,
                update.sync_origin.is_full_sync(),
                &device.jid().unwrap_or_default(),
                ts_millis,
            )
            .await;
            add_session_id(device, &mut env);
            webhook.send(events::CHAT_ARCHIVE, env, &device.webhook());
        }
        Event::ContactUpdate(update) => {
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            if let Err(error) = ingest::store_contact(
                device.chats(),
                &resolver,
                &device.storage_partition(),
                &update.jid,
                &update.action,
            )
            .await
            {
                tracing::warn!(device = %device.id(), %error, "failed to store contact");
            }
        }
        Event::DeleteMessageForMeUpdate(update) => {
            let Some(client) = device.client() else {
                return;
            };
            let partition = device.storage_partition();
            // GOWA looks the id up per device, then deletes that stored row.
            let stored = match device
                .chats()
                .get_message(&partition, &update.message_id)
                .await
            {
                Ok(Some(m)) => m,
                Ok(None) => return,
                Err(error) => {
                    tracing::error!(device = %device.id(), %error, "failed to look up deleted message");
                    return;
                }
            };
            if let Err(error) = device
                .chats()
                .delete_message(&partition, &stored.chat_jid, &stored.id)
                .await
            {
                tracing::error!(device = %device.id(), %error, "failed to delete message");
            }
            let own = device.jid().unwrap_or_default();
            let from = update
                .participant_jid
                .clone()
                .or_else(|| {
                    if update.from_me {
                        own.parse::<Jid>().ok()
                    } else {
                        Some(update.chat_jid.clone())
                    }
                })
                .unwrap_or_else(|| update.chat_jid.clone());
            let resolver = ClientResolver::new(client, media.clone(), device);
            let view = events::DeletedView {
                id: stored.id.clone(),
                from,
                event_chat: update.chat_jid.clone(),
                chat_id: stored.chat_jid.clone(),
                content: stored.content.clone(),
                sender: stored.sender.clone(),
                timestamp: stored.timestamp,
                was_from_me: stored.is_from_me,
                media_type: stored.media_type.clone(),
                filename: stored.filename.clone(),
            };
            let mut env =
                events::message_deleted_envelope(&resolver, &view, &own, super::now()).await;
            add_session_id(device, &mut env);
            webhook.send(events::MESSAGE_DELETED, env, &device.webhook());
        }
        Event::LabelEditUpdate(update) => {
            use crate::wa::sdk::protobuf::Enumeration;
            let a = &update.action;
            let view = events::LabelEditView {
                label_id: update.label_id.clone(),
                name: a.name.clone(),
                color: a.color,
                predefined_id: a.predefined_id,
                deleted: a.deleted,
                order_index: a.order_index,
                is_active: a.is_active,
                kind: a.r#type.map(|t| t.proto_name().to_owned()),
                is_immutable: a.is_immutable,
                mute_end_time_ms: a.mute_end_time_ms,
            };
            let ts = update
                .action_timestamp
                .map_or_else(super::now, |t| t.as_secs());
            let mut env = events::label_edit_envelope(&view, &device.jid().unwrap_or_default(), ts);
            add_session_id(device, &mut env);
            webhook.send(events::LABEL_EDIT, env, &device.webhook());
        }
        Event::LabelAssociationUpdate(update) => {
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let ts = update
                .action_timestamp
                .map_or_else(super::now, |t| t.as_secs());
            let mut env = events::label_association_envelope(
                &resolver,
                &update.label_id,
                update.action.labeled.unwrap_or_default(),
                &update.chat_jid,
                &device.jid().unwrap_or_default(),
                ts,
            )
            .await;
            add_session_id(device, &mut env);
            webhook.send(events::LABEL_ASSOCIATION, env, &device.webhook());
        }
        Event::NewsletterLiveUpdate(update) => {
            let rows: Vec<events::LiveMessageView> = update
                .messages
                .iter()
                .map(|m| events::LiveMessageView {
                    server_id: m.server_id,
                    forwards_count: m.forwards_count.unwrap_or(0),
                    reactions: m
                        .reactions
                        .iter()
                        .map(|r| (r.code.clone(), r.count))
                        .collect(),
                })
                .collect();
            let mut env = events::newsletter_message_envelope(
                &update.newsletter_jid,
                &rows,
                &device.jid().unwrap_or_default(),
                super::now(),
            );
            add_session_id(device, &mut env);
            webhook.send(events::NEWSLETTER_MESSAGE, env, &device.webhook());
        }
        Event::MexNotification(update) => {
            let device_id = device.jid().unwrap_or_default();
            if let Some((event, mut env)) =
                events::newsletter_change_envelope(&update.payload, &device_id, super::now())
            {
                add_session_id(device, &mut env);
                webhook.send(event, env, &device.webhook());
            }
        }
        Event::ServerAck(ack) => {
            // Only a sent message's verdict matters (see `device::acks`).
            if ack.class.as_deref() == Some("message") {
                device.acks.record(&ack.id, ack.error.clone());
            }
        }
        Event::ReachoutTimelockUpdate(update) => {
            let state = &update.state;
            let is_active = state.is_active.unwrap_or_default();
            let ends_at = state
                .time_enforcement_ends
                .as_deref()
                .and_then(|t| t.parse::<i64>().ok())
                .filter(|t| *t > 0);
            let payload = events::reachout_timelock_payload(
                is_active,
                state.enforcement_type.as_deref().unwrap_or_default(),
                ends_at,
            );
            let message = if is_active {
                let mut m = "Reach-out timelock active: WhatsApp is restricting this account from starting new chats".to_owned();
                if let Some(at) = ends_at {
                    m = format!("{m} until {}", events::rfc3339(at));
                }
                tracing::warn!(device = %device.id(), "{m}");
                pause_blasts(
                    device,
                    "WhatsApp restricted the account. Check the account before resuming.",
                )
                .await;
                m
            } else {
                "Reach-out timelock lifted".to_owned()
            };
            let env = events::device_envelope(
                events::DEVICE_REACHOUT_TIMELOCK,
                device.id(),
                device.jid().as_deref(),
                payload.clone(),
                super::now(),
            );
            webhook.send(events::DEVICE_REACHOUT_TIMELOCK, env, &device.webhook());
            let mut result = payload;
            result["device_id"] = device.id().into();
            hub.publish("DEVICE_REACHOUT_TIMELOCK", message, result);
        }
        Event::Presence(update) => {
            use crate::wa::sdk::wacore::types::presence::PresenceStatus;
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let mut env = events::presence_envelope(
                &resolver,
                &update.from,
                matches!(update.status, PresenceStatus::Available),
                update.last_seen.map(|t| t.as_secs()),
                &device.jid().unwrap_or_default(),
                super::now(),
            )
            .await;
            add_session_id(device, &mut env);
            webhook.send(events::PRESENCE, env, &device.webhook());
        }
        Event::IncomingCall(call) => {
            incoming_call(device, call, webhook, media, call_logs, voip).await;
        }
        Event::GroupUpdate(update) => {
            group_update(device, update, webhook, media).await;
        }
        Event::Notification(node) if webhook.enabled() => {
            use crate::wa::sdk::wacore::stanza::groups::GroupNotification;
            let node = node.get();
            if node.get_attr("type").is_none_or(|t| t.as_str() != "w:gp2") {
                return;
            }
            let (Some(client), Some(n)) =
                (device.client(), GroupNotification::try_from_node_ref(node))
            else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let account = device.jid().unwrap_or_default();
            if let Some(env) = events::group_info_envelope(&resolver, &n, &account).await {
                send_group_info(device, webhook, env);
            }
        }
        Event::PictureUpdate(update) if webhook.enabled() => {
            let Some(client) = device.client() else {
                return;
            };
            let resolver = ClientResolver::new(client, media.clone(), device);
            let account = device.jid().unwrap_or_default();
            if let Some(env) = events::group_picture_envelope(&resolver, update, &account).await {
                send_group_info(device, webhook, env);
            }
        }
        // whatsmeow does not report a failure it reconnects from by itself.
        Event::ConnectFailure(failure) if !failure.reason.should_reconnect() => {
            let (code, message) = (failure.reason.code(), failure.message.as_deref());
            tracing::warn!(device = %device.id(), code, ?message, "connection refused");
            let payload = events::connect_failure_payload(code, message);
            send_disconnected(device, webhook, payload);
        }
        Event::ClientOutdated(_) => {
            tracing::error!(device = %device.id(), "WhatsApp rejected this client version; update ruwa");
            let payload = events::disconnected_payload("client_outdated", false);
            send_disconnected(device, webhook, payload);
        }
        Event::StreamReplaced(_) => {
            tracing::warn!(device = %device.id(), "stream replaced by another client");
            voip.clear_device(device.id());
            let payload = events::disconnected_payload("stream_replaced", false);
            send_disconnected(device, webhook, payload);
            hub.publish(
                "DEVICE_STREAM_REPLACED",
                "Device connection was replaced by another client using the same session",
                serde_json::json!({ "device_id": device.id() }),
            );
        }
        _ => {}
    }
}

/// Offer → optional auto-reject (`WHATSAPP_AUTO_REJECT_CALL`, 10 s), persist to
/// `call_logs`, record for `POST /call/answer`, and emit `call.offer` webhook.
/// Also handles `call.accept` / `call.reject` / `call.terminate` state events.
async fn incoming_call(
    device: &Arc<DeviceInstance>,
    call: &crate::wa::sdk::wacore::types::call::IncomingCall,
    webhook: &Dispatcher,
    media: &MediaSettings,
    call_logs: &crate::storage::call_log::CallLogStore,
    voip: &crate::usecase::voip::VoipManager,
) {
    use crate::wa::sdk::wacore::types::call::CallAction;

    let Some(client) = device.client() else {
        return;
    };
    let ts = call.timestamp.map_or_else(super::now, |t| t.as_secs());
    let resolver = ClientResolver::new(client.clone(), media.clone(), device);

    match &call.action {
        CallAction::Offer {
            call_id,
            call_creator,
            group_jid,
            ..
        } => {
            let mut auto_rejected = false;
            if media.auto_reject_call && !call.is_call_ended() {
                let voip_sdk = client.voip();
                let reject = voip_sdk.reject_call(call_id, &call.from, call_creator);
                match tokio::time::timeout(std::time::Duration::from_secs(10), reject).await {
                    Ok(Ok(())) => auto_rejected = true,
                    Ok(Err(error)) => {
                        tracing::error!(device = %device.id(), %error, "failed to auto-reject call");
                    }
                    Err(_) => tracing::error!(device = %device.id(), "auto-reject call timed out"),
                }
            } else if !call.is_call_ended() {
                voip.record_incoming(device.id(), call.clone());
            }

            let _ = call_logs
                .insert(crate::storage::call_log::CallLogRecord {
                    id: format!("call:{}:{call_id}", device.id()),
                    device_id: device.id().to_owned(),
                    call_id: call_id.clone(),
                    chat_jid: group_jid
                        .as_ref()
                        .unwrap_or(call_creator)
                        .to_non_ad()
                        .to_string(),
                    sender_jid: call_creator.to_non_ad().to_string(),
                    timestamp: ts,
                    is_from_me: false,
                    auto_rejected,
                    remote_platform: call.platform.clone().unwrap_or_default(),
                    remote_version: call.version.clone().unwrap_or_default(),
                    group_jid: group_jid
                        .as_ref()
                        .map(|g| g.to_non_ad().to_string())
                        .unwrap_or_default(),
                })
                .await;

            let view = events::CallOfferView {
                call_id: call_id.clone(),
                from: call_creator.clone(),
                auto_rejected,
                is_call_ended: call.is_call_ended(),
                terminate_reason: call.terminate_reason().unwrap_or_default().to_owned(),
                platform: call.platform.clone().unwrap_or_default(),
                version: call.version.clone().unwrap_or_default(),
                group: group_jid.clone(),
            };
            let mut env = events::call_offer_envelope(&resolver, &view, device.id(), ts).await;
            add_session_id(device, &mut env);
            webhook.send(events::CALL_OFFER, env, &device.webhook());
        }
        CallAction::Accept {
            call_id,
            call_creator,
            ..
        } => {
            let view = events::CallStateView {
                call_id: call_id.clone(),
                from: call_creator.clone(),
                by: Some(call.from.clone()),
                reason: String::new(),
                group: None,
            };
            let mut env =
                events::call_state_envelope(&resolver, events::CALL_ACCEPT, &view, device.id(), ts)
                    .await;
            add_session_id(device, &mut env);
            webhook.send(events::CALL_ACCEPT, env, &device.webhook());
        }
        CallAction::Reject {
            call_id,
            call_creator,
            reason,
            ..
        } => {
            voip.note_remote_end(device.id(), call_id, "declined", reason.as_deref());
            let view = events::CallStateView {
                call_id: call_id.clone(),
                from: call_creator.clone(),
                by: Some(call.from.clone()),
                reason: reason.clone().unwrap_or_default(),
                group: None,
            };
            let mut env =
                events::call_state_envelope(&resolver, events::CALL_REJECT, &view, device.id(), ts)
                    .await;
            add_session_id(device, &mut env);
            webhook.send(events::CALL_REJECT, env, &device.webhook());
        }
        CallAction::Terminate {
            call_id,
            call_creator,
            reason,
            ..
        } => {
            let end_reason = match reason.as_deref() {
                Some("timeout") => "no_answer",
                Some("reject" | "busy") => "declined",
                _ => "peer_ended",
            };
            voip.note_remote_end(device.id(), call_id, end_reason, reason.as_deref());
            let view = events::CallStateView {
                call_id: call_id.clone(),
                from: call_creator.clone(),
                by: Some(call.from.clone()),
                reason: reason.clone().unwrap_or_default(),
                group: None,
            };
            let mut env = events::call_state_envelope(
                &resolver,
                events::CALL_TERMINATE,
                &view,
                device.id(),
                ts,
            )
            .await;
            add_session_id(device, &mut env);
            webhook.send(events::CALL_TERMINATE, env, &device.webhook());
        }
        _ => {}
    }
}

/// `w:gp2` notifications → `group.participants` / `group.info` /
/// `group.joined` webhooks (GOWA `handleGroupInfo`, `handleJoinedGroup`) and
/// the stored chat name on a subject change.
async fn group_update(
    device: &Arc<DeviceInstance>,
    update: &crate::wa::sdk::wacore::types::events::GroupUpdate,
    webhook: &Dispatcher,
    media: &MediaSettings,
) {
    use crate::wa::sdk::wacore::stanza::groups::GroupNotificationAction as A;

    let Some(client) = device.client() else {
        return;
    };
    let resolver = ClientResolver::new(client, media.clone(), device);
    let device_id = device.jid().unwrap_or_default();
    let ts = update.timestamp.as_secs();
    let group = &update.group_jid;
    let own_user = device_id.parse::<Jid>().ok().map(|j| j.user.to_string());
    let is_own = |j: &Jid| own_user.as_deref() == Some(&*j.user);

    let participants = |list: &[crate::wa::sdk::wacore::stanza::groups::GroupParticipantInfo]| {
        list.iter()
            .map(|p| p.phone_number.clone().unwrap_or_else(|| p.jid.clone()))
            .collect::<Vec<Jid>>()
    };
    let mut sent: Vec<(&str, serde_json::Map<String, Value>)> = Vec::new();
    match &*update.action {
        A::Add {
            participants: list,
            reason,
            ..
        } => {
            let jids = participants(list);
            sent.push((
                events::GROUP_PARTICIPANTS,
                events::group_participants_envelope(
                    &resolver, group, "join", &jids, &device_id, ts,
                )
                .await,
            ));
            if let Some(me) = jids
                .iter()
                .chain(list.iter().map(|p| &p.jid))
                .find(|j| is_own(j))
            {
                let name = device
                    .chats()
                    .get_chat(&device.storage_partition(), &group.to_non_ad().to_string())
                    .await
                    .ok()
                    .flatten()
                    .map(|c| c.name)
                    .unwrap_or_default();
                let reason = match reason.as_deref() {
                    Some("invite") => "invite",
                    _ => "",
                };
                sent.push((
                    events::GROUP_JOINED,
                    events::group_joined_envelope(group, me, reason, &name, &device_id, ts),
                ));
            }
        }
        A::Remove {
            participants: list, ..
        } => sent.push((
            events::GROUP_PARTICIPANTS,
            events::group_participants_envelope(
                &resolver,
                group,
                "leave",
                &participants(list),
                &device_id,
                ts,
            )
            .await,
        )),
        A::Promote {
            participants: list, ..
        } => sent.push((
            events::GROUP_PARTICIPANTS,
            events::group_participants_envelope(
                &resolver,
                group,
                "promote",
                &participants(list),
                &device_id,
                ts,
            )
            .await,
        )),
        A::Demote {
            participants: list, ..
        } => sent.push((
            events::GROUP_PARTICIPANTS,
            events::group_participants_envelope(
                &resolver,
                group,
                "demote",
                &participants(list),
                &device_id,
                ts,
            )
            .await,
        )),
        // Its webhook is built from the whole notification.
        A::Subject { subject, .. } => {
            if let Err(error) = device
                .chats()
                .rename_chat(
                    &device.storage_partition(),
                    &group.to_non_ad().to_string(),
                    subject,
                )
                .await
            {
                tracing::warn!(device = %device.id(), %error, "failed to rename group chat");
            }
        }
        _ => {}
    }
    for (name, mut env) in sent {
        add_session_id(device, &mut env);
        webhook.send(name, env, &device.webhook());
    }
}

/// GOWA `addWebhookSessionID`: tag events with the slot that emitted them.
fn add_session_id(device: &DeviceInstance, env: &mut serde_json::Map<String, Value>) {
    events::stamp_v10(env, device.id(), device.jid().as_deref(), super::now());
}

fn incoming(inbound: &InboundMessage) -> IncomingMessage {
    let info = &inbound.info;
    let verified_name = info.verified_name.as_ref().and_then(|v| v.name.clone());
    IncomingMessage {
        id: info.id.to_string(),
        chat: info.source.chat.clone(),
        sender: info.source.sender.clone(),
        is_from_me: info.source.is_from_me,
        push_name: info.push_name.to_string(),
        timestamp: info.timestamp.as_secs(),
        is_business: info.verified_name.is_some(),
        verified_name,
        sender_alt: info.source.sender_alt.clone(),
        admin_revoke: info.edit
            == crate::wa::sdk::wacore::types::message::EditAttribute::AdminRevoke,
        verified_level: info.verified_level.clone(),
        message: inbound.message.clone(),
    }
}

/// The account's own JID (non-AD phone number).
pub(super) fn own_jid(client: &Client) -> Option<Jid> {
    client.pn().map(|pn| pn.to_non_ad())
}

fn send_disconnected(device: &DeviceInstance, webhook: &Dispatcher, payload: Value) {
    let env = events::device_envelope(
        events::DEVICE_DISCONNECTED,
        device.id(),
        device.jid().as_deref(),
        payload,
        super::now(),
    );
    webhook.send(events::DEVICE_DISCONNECTED, env, &device.webhook());
}

fn send_group_info(
    device: &DeviceInstance,
    webhook: &Dispatcher,
    mut env: serde_json::Map<String, Value>,
) {
    add_session_id(device, &mut env);
    webhook.send(events::GROUP_INFO, env, &device.webhook());
}

/// GOWA `queueRestrictedBlasts`.
async fn pause_blasts(device: &DeviceInstance, reason: &str) {
    if let Some(account) = device.jid() {
        device.blasts().pause_account(&account, reason).await;
    }
}
