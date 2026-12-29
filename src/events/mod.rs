//! Maps WhatsApp events to GOWA webhook envelopes (docs/SPEC.md §5.2).
//!
//! Inputs are small views (`IncomingMessage`, `ReceiptView`) built by the
//! device layer, so payload building is testable without a live client.
//! Ports GOWA `infrastructure/whatsapp/event_message.go`, `event_receipt.go`
//! and `event_device.go`.

mod device;
mod group;
mod message;
mod misc;
pub mod poll;
mod receipt;

pub use device::{
    connect_failure_payload, connect_failure_reason, device_envelope, disconnected_payload,
    logged_out_payload, next_device_sequence, paired_payload, qr_payload,
    reachout_timelock_payload, temp_ban_reason, temporary_ban_payload,
};
pub use group::{
    group_info_envelope, group_joined_envelope, group_participants_envelope, group_picture_envelope,
};
pub(crate) use message::is_status;
pub use message::{DeletedView, message_deleted_envelope, message_payload};
pub use misc::{
    CallOfferView, CallStateView, ChatPresenceView, LabelEditView, LiveMessageView,
    call_offer_envelope, call_state_envelope, chat_archive_envelope, chat_presence_envelope,
    label_association_envelope, label_edit_envelope, newsletter_change_envelope,
    newsletter_message_envelope, presence_envelope,
};
pub use poll::definition as poll_definition;
pub use receipt::{receipt_envelope, should_forward_receipt};

use std::{future::Future, sync::Arc};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value};

use crate::{
    storage::chat::{PollDefinition, PollOption},
    wa::{self, Jid, proto},
};

pub const MESSAGE: &str = "message";
pub const MESSAGE_REACTION: &str = "message.reaction";
pub const MESSAGE_REVOKED: &str = "message.revoked";
pub const MESSAGE_EDITED: &str = "message.edited";
pub const MESSAGE_ACK: &str = "message.ack";
pub const DEVICE_LOGGED_OUT: &str = "device.logged_out";
pub const DEVICE_PAIRED: &str = "device.paired";
pub const DEVICE_CONNECTED: &str = "device.connected";
pub const DEVICE_DISCONNECTED: &str = "device.disconnected";
pub const DEVICE_QR: &str = "device.qr";
pub const CHAT_ARCHIVE: &str = "chat.archive";
pub const CHAT_PRESENCE: &str = "chat_presence";
pub const DEVICE_TEMPORARY_BAN: &str = "device.temporary_ban";
pub const DEVICE_REACHOUT_TIMELOCK: &str = "device.reachout_timelock";
pub const LABEL_EDIT: &str = "label.edit";
pub const LABEL_ASSOCIATION: &str = "label.association";
pub const NEWSLETTER_MESSAGE: &str = "newsletter.message";
pub const NEWSLETTER_JOINED: &str = "newsletter.joined";
pub const NEWSLETTER_LEFT: &str = "newsletter.left";
pub const NEWSLETTER_MUTE: &str = "newsletter.mute";
pub const MESSAGE_DELETED: &str = "message.deleted";
pub const PRESENCE: &str = "presence";
pub const CALL_OFFER: &str = "call.offer";
pub const CALL_ACCEPT: &str = "call.accept";
pub const CALL_REJECT: &str = "call.reject";
pub const CALL_TERMINATE: &str = "call.terminate";
pub const GROUP_PARTICIPANTS: &str = "group.participants";
pub const GROUP_INFO: &str = "group.info";
pub const GROUP_JOINED: &str = "group.joined";

/// Async lookups the payload builder needs from the live session.
pub trait Resolver: Send + Sync {
    /// Phone-number JID for a LID, when the mapping is known.
    fn pn_for_lid(&self, lid: &Jid) -> impl Future<Output = Option<Jid>> + Send;

    /// GOWA `sender_display_name`. `push_name` is the live push name, if any.
    fn display_name(
        &self,
        sender: &Jid,
        is_from_me: bool,
        push_name: &str,
    ) -> impl Future<Output = String> + Send;

    /// `WHATSAPP_AUTO_DOWNLOAD_MEDIA`.
    fn auto_download(&self) -> bool;

    /// `WHATSAPP_IGNORE_STATUS_MEDIA`: no auto-download for status media.
    fn ignore_status_media(&self) -> bool {
        false
    }

    /// Download and save incoming media; returns the stored path
    /// (`statics/media/<unix>-<uuid><ext>`).
    fn save_media<'a>(
        &'a self,
        media: MediaRef<'a>,
    ) -> impl Future<Output = anyhow::Result<String>> + Send + 'a;

    /// Whether `user` (or its alternate address) currently administers
    /// `group`. A failed lookup is not an admin.
    fn is_group_admin(
        &self,
        group: &Jid,
        user: &Jid,
        alt: Option<&Jid>,
    ) -> impl Future<Output = bool> + Send {
        let _ = (group, user, alt);
        async { false }
    }

    /// The stored poll with this id under one of `chats`, else the only
    /// one with this id on the account (GOWA `loadPollDefinition`).
    fn poll_definition(
        &self,
        chats: &[String],
        poll_id: &str,
    ) -> impl Future<Output = Option<PollDefinition>> + Send {
        let _ = (chats, poll_id);
        async { None }
    }

    /// Store an edited poll definition (empty `device_id`: this account).
    fn save_poll_definition(&self, definition: PollDefinition) -> impl Future<Output = ()> + Send {
        let _ = definition;
        async {}
    }

    /// Add an option to a stored poll.
    fn append_poll_option(
        &self,
        chat: &str,
        poll_id: &str,
        option: PollOption,
    ) -> impl Future<Output = ()> + Send {
        let _ = (chat, poll_id, option);
        async {}
    }

    /// Selected option hashes of a vote on `poll`; `None` when it cannot
    /// be opened.
    fn decrypt_poll_vote(
        &self,
        poll: &PollDefinition,
        vote: &IncomingMessage,
        enc_payload: &[u8],
        enc_iv: &[u8],
    ) -> impl Future<Output = Option<Vec<Vec<u8>>>> + Send {
        let _ = (poll, vote, enc_payload, enc_iv);
        async { None }
    }

    /// The message inside a poll edit or add-option envelope.
    fn decrypt_poll_update(
        &self,
        poll: &PollDefinition,
        update: &IncomingMessage,
        envelope: &proto::message::SecretEncryptedMessage,
    ) -> impl Future<Output = Option<proto::Message>> + Send {
        let _ = (poll, update, envelope);
        async { None }
    }
}

/// Downloadable media inside a message.
#[derive(Debug, Clone, Copy)]
pub enum MediaRef<'a> {
    Image(&'a proto::message::ImageMessage),
    Video(&'a proto::message::VideoMessage),
    Audio(&'a proto::message::AudioMessage),
    Document(&'a proto::message::DocumentMessage),
    Sticker(&'a proto::message::StickerMessage),
}

/// One decrypted inbound (or self-synced) message.
#[derive(Debug, Clone)]
pub struct IncomingMessage {
    pub id: String,
    pub chat: Jid,
    pub sender: Jid,
    pub is_from_me: bool,
    pub push_name: String,
    pub timestamp: i64,
    pub verified_name: Option<String>,
    pub verified_level: Option<String>,
    pub is_business: bool,
    /// Alternate address of the sender (PN for a LID sender and vice versa).
    pub sender_alt: Option<Jid>,
    /// Stanza `edit="8"`: a group admin deleting someone else's message.
    pub admin_revoke: bool,
    pub message: Arc<proto::Message>,
}

/// One delivery/read receipt.
#[derive(Debug, Clone)]
pub struct ReceiptView {
    pub chat: Jid,
    pub sender: Jid,
    pub is_from_me: bool,
    pub message_ids: Vec<String>,
    /// Wire receipt type (`delivery`, `read`, `read-self`, `played`, ...).
    pub receipt_type: String,
    pub timestamp: i64,
}

pub fn rfc3339(unix_secs: i64) -> String {
    DateTime::<Utc>::from_timestamp(unix_secs, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// RFC 3339 UTC with millisecond precision (used by `chat.archive`).
pub fn rfc3339_millis(unix_millis: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(unix_millis)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// `APP_TIMEZONE` (GOWA `config.AppLocation`), set once at startup.
static APP_TIMEZONE: std::sync::OnceLock<chrono_tz::Tz> = std::sync::OnceLock::new();

/// Set the REST response zone. Only the first call takes effect.
pub fn set_app_timezone(tz: chrono_tz::Tz) {
    let _ = APP_TIMEZONE.set(tz);
}

/// RFC 3339 in `tz`: `Z` for a zero offset, `+07:00` otherwise (Go `time.RFC3339`).
pub fn rfc3339_in(unix_secs: i64, tz: chrono_tz::Tz) -> String {
    DateTime::<Utc>::from_timestamp(unix_secs, 0)
        .unwrap_or_default()
        .with_timezone(&tz)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// REST response timestamps (chats, messages, newsletters) in `APP_TIMEZONE`.
/// Webhooks and storage keep [`rfc3339`] (UTC), as in GOWA.
pub fn app_rfc3339(unix_secs: i64) -> String {
    rfc3339_in(
        unix_secs,
        APP_TIMEZONE.get().copied().unwrap_or(chrono_tz::UTC),
    )
}

/// `{event, device_id, payload}` (GOWA `forwardMessageToWebhook`).
pub fn envelope(event: &str, device_id: &str, payload: Map<String, Value>) -> Map<String, Value> {
    let mut env = Map::new();
    env.insert("event".into(), event.into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    env.insert("payload".into(), Value::Object(payload));
    env
}

/// Applies GOWA v10 unified device identity (`device_id` = REST slot ID,
/// `device_jid` = account JID, no `session_id`) and ensures a top-level
/// `timestamp` is present.
pub fn stamp_v10(
    env: &mut Map<String, Value>,
    device_id: &str,
    device_jid: Option<&str>,
    now: i64,
) {
    env.remove("session_id");
    if device_id.is_empty() {
        env.remove("device_id");
    } else {
        env.insert("device_id".into(), device_id.into());
    }
    if let Some(jid) = device_jid.filter(|j| !j.is_empty()) {
        env.insert("device_jid".into(), jid.into());
    } else {
        env.remove("device_jid");
    }
    env.entry("timestamp".to_owned())
        .or_insert_with(|| rfc3339(now).into());
}

pub(super) async fn normalize<R: Resolver>(r: &R, jid: &Jid) -> Jid {
    if jid.is_lid()
        && let Some(pn) = r.pn_for_lid(jid).await
    {
        return pn.to_non_ad();
    }
    jid.to_non_ad()
}

/// `chat_id` / `chat_lid` / `from` / `from_lid` (GOWA `buildFromFields`).
pub(super) async fn from_fields<R: Resolver>(
    r: &R,
    chat: &Jid,
    sender: &Jid,
    p: &mut Map<String, Value>,
) {
    let chat = chat.to_non_ad();
    if chat.is_lid() {
        p.insert("chat_lid".into(), chat.to_string().into());
    }
    p.insert(
        "chat_id".into(),
        normalize(r, &chat).await.to_string().into(),
    );
    if sender.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(sender).into());
    }
    p.insert("from".into(), normalize(r, sender).await.to_string().into());
}

#[cfg(test)]
use message::replace_lid_mentions;
#[cfg(test)]
mod tests;
