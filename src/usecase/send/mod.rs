//! `/send/*` logic, mirroring GOWA `usecase/send.go` and
//! `validations/send_validation.go`.

pub mod interactive;
pub mod media;
pub mod poll;
pub mod presence;
pub mod rich;
pub mod sticker;

pub use interactive::{
    InteractiveReplyRequest, InteractiveRequest, send_interactive, send_interactive_reply,
};
pub use media::{
    AudioRequest, FileRequest, ImageRequest, SendSettings, VideoRequest, send_audio, send_file,
    send_image, send_video,
};
pub(crate) use media::{
    VideoBuild, audio_message, image_message, is_http_url, prepare_image, upload, video_message,
};
pub use poll::{PollRequest, send_poll};
pub use presence::{ChatPresenceRequest, PresenceRequest, send_chat_presence, send_presence};
pub(crate) use rich::link_preview_message;
pub use rich::{
    ContactRequest, LinkRequest, LocationRequest, send_contact, send_link, send_location,
};
pub use sticker::{StickerRequest, send_sticker};

use std::{collections::BTreeMap, sync::Arc};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::blast::{Attempt, Stage};
use crate::{
    device::{
        DeviceInstance,
        pacing::{Hold, Outcome},
    },
    error::{ApiError, ApiResult},
    wa::{
        Jid,
        jid::{self, parse_jid},
        message as msgx, proto,
        sdk::{
            prelude::{Client, SendError, SendOptions, SendRequest},
            protobuf::MessageField,
        },
    },
};

/// Allowed disappearing-message durations, in seconds.
const VALID_DURATIONS: [i64; 4] = [0, 86_400, 604_800, 7_776_000];
const EVERYONE: &str = "@everyone";

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct MessageRequest {
    pub phone: String,
    pub message: String,
    pub reply_message_id: Option<String>,
    pub is_forwarded: bool,
    pub duration: Option<i64>,
    pub mentions: Vec<String>,
    pub allow_reshare: bool,
    /// Post as a status of the group in `phone` (GOWA v10.12.0).
    pub as_group_status: bool,
    /// GOWA v10.6.0 text status styling (`status@broadcast` or `as_group_status`): `#RRGGBB`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub background_color: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text_color: String,
    /// A `FontType` name, case-insensitive (`SYSTEM`, `FB_SCRIPT`, ...).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
}

/// GOWA `statusColor`: an opaque ARGB from a validated `#RRGGBB`.
fn status_color(color: &str) -> Option<u32> {
    let rgb = u32::from_str_radix(color.strip_prefix('#')?, 16).ok()?;
    Some(0xff00_0000 | rgb)
}

fn is_status_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// waE2E `ExtendedTextMessage_FontType_value`.
fn status_font(name: &str) -> Option<proto::message::extended_text_message::FontType> {
    use proto::message::extended_text_message::FontType as F;
    Some(match name.to_ascii_uppercase().as_str() {
        "SYSTEM" => F::SYSTEM,
        "SYSTEM_TEXT" => F::SYSTEM_TEXT,
        "FB_SCRIPT" => F::FB_SCRIPT,
        "SYSTEM_BOLD" => F::SYSTEM_BOLD,
        "MORNINGBREEZE_REGULAR" => F::MORNINGBREEZE_REGULAR,
        "CALISTOGA_REGULAR" => F::CALISTOGA_REGULAR,
        "EXO2_EXTRABOLD" => F::EXO2_EXTRABOLD,
        "COURIERPRIME_BOLD" => F::COURIERPRIME_BOLD,
        _ => return None,
    })
}

/// GOWA `ValidateSendMessage` styling rules.
fn validate_styling(req: &MessageRequest) -> ApiResult<()> {
    if req.background_color.is_empty() && req.text_color.is_empty() && req.font.is_empty() {
        return Ok(());
    }
    if req.phone.trim() != "status@broadcast" && !req.as_group_status {
        return Err(ApiError::validation(
            "text styling requires phone status@broadcast or as_group_status",
        ));
    }
    for color in [&req.background_color, &req.text_color] {
        if !color.is_empty() && !is_status_color(color) {
            return Err(ApiError::validation("status colors must use #RRGGBB"));
        }
    }
    if !req.font.is_empty() && status_font(&req.font).is_none() {
        return Err(ApiError::validation("unknown status font"));
    }
    Ok(())
}

/// GOWA `domains/send.GenericResponse`.
#[derive(Debug, Default, Serialize)]
pub struct SendResponse {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message_id: String,
    pub status: String,
    /// Set when the request was scheduled instead of sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub schedule_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scheduled_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next_run_at: String,
}

/// ozzo-validation style `Required` errors: `"a: cannot be blank; b: cannot be blank."`.
pub(crate) fn required(fields: &[(&str, &str)]) -> ApiResult<()> {
    let missing: BTreeMap<&str, &str> = fields
        .iter()
        .filter(|(_, v)| v.trim().is_empty())
        .map(|(k, _)| (*k, "cannot be blank"))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let joined = missing
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("; ");
    Err(ApiError::validation(format!("{joined}.")))
}

/// GOWA `validatePhoneNumber`.
pub(crate) fn validate_phone_number(phone: &str) -> ApiResult<()> {
    let phone = phone.trim();
    let phone = phone.strip_prefix('+').unwrap_or(phone);
    if phone.is_empty() {
        return Err(ApiError::validation("phone number cannot be empty"));
    }
    if phone.starts_with('0') {
        return Err(ApiError::validation(
            "phone number must be in international format (should not start with 0). For Indonesian numbers, use 62xxx format instead of 08xxx",
        ));
    }
    Ok(())
}

pub(crate) fn validate_duration(duration: Option<i64>) -> ApiResult<()> {
    match duration {
        Some(d) if !VALID_DURATIONS.contains(&d) => Err(ApiError::validation(
            "duration must be one of: 0 (no expiry), 86400 (24h), 604800 (7d), 7776000 (90d)",
        )),
        _ => Ok(()),
    }
}

pub(crate) fn validate_allow_reshare(
    allow: bool,
    phone: &str,
    as_group_status: bool,
) -> ApiResult<()> {
    if allow && phone.trim() != "status@broadcast" && !as_group_status {
        return Err(ApiError::validation(
            "allow_reshare is only supported when phone is status@broadcast or as_group_status",
        ));
    }
    Ok(())
}

pub(crate) fn validate_group_status(
    as_group_status: bool,
    phone: &str,
    duration: Option<i64>,
    reply_message_id: Option<&str>,
    view_once: bool,
    as_note: bool,
) -> ApiResult<()> {
    if !as_group_status {
        return Ok(());
    }
    if !phone.trim().ends_with("@g.us") {
        return Err(ApiError::validation("as_group_status requires a group JID"));
    }
    if duration.is_some() {
        return Err(ApiError::validation(
            "duration cannot be combined with as_group_status",
        ));
    }
    if reply_message_id.is_some_and(|s| !s.trim().is_empty()) {
        return Err(ApiError::validation(
            "reply_message_id cannot be combined with as_group_status",
        ));
    }
    if view_once {
        return Err(ApiError::validation(
            "view_once cannot be combined with as_group_status",
        ));
    }
    if as_note {
        return Err(ApiError::validation(
            "as_note cannot be combined with as_group_status",
        ));
    }
    Ok(())
}

/// Check that the account can post a status in `group` (`403 GROUP_ADMIN_REQUIRED`
/// when the group is announce-only and this account is not an admin).
pub(crate) async fn require_group_status_permission(client: &Client, group: &Jid) -> ApiResult<()> {
    let meta = client
        .groups()
        .fetch_metadata(group)
        .await
        .map_err(ApiError::internal)?;
    if !meta.is_announcement {
        return Ok(());
    }
    let own_pn = client.pn().map(|j| j.to_non_ad().to_string());
    let own_lid = client.lid().map(|j| j.to_non_ad().to_string());
    let is_admin = meta.participants.iter().any(|p| {
        if !(p.is_admin() || p.is_super_admin()) {
            return false;
        }
        let j = p.jid.to_non_ad().to_string();
        let pn = p.phone_number.as_ref().map(|x| x.to_non_ad().to_string());
        let lid = p.lid.as_ref().map(|x| x.to_non_ad().to_string());
        own_pn
            .as_deref()
            .is_some_and(|me| j == me || pn.as_deref() == Some(me))
            || own_lid
                .as_deref()
                .is_some_and(|me| j == me || lid.as_deref() == Some(me))
    });
    if !is_admin {
        return Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "GROUP_ADMIN_REQUIRED",
            "only admins can post a status in this group",
        ));
    }
    Ok(())
}

pub(crate) fn validate_mentions(mentions: &[String]) -> ApiResult<()> {
    for mention in mentions.iter().filter(|m| *m != EVERYONE) {
        if validate_phone_number(mention).is_err() {
            return Err(ApiError::validation(format!(
                "mention {mention}: phone number must be in international format"
            )));
        }
    }
    Ok(())
}

/// GOWA `ValidateSendMessage` (run after `SanitizePhone`).
pub fn validate_message(req: &MessageRequest) -> ApiResult<()> {
    required(&[("phone", &req.phone), ("message", &req.message)])?;
    validate_phone_number(&req.phone)?;
    validate_duration(req.duration)?;
    validate_group_status(
        req.as_group_status,
        &req.phone,
        req.duration,
        req.reply_message_id.as_deref(),
        false,
        false,
    )?;
    validate_allow_reshare(req.allow_reshare, &req.phone, req.as_group_status)?;
    validate_styling(req)?;
    validate_mentions(&req.mentions)
}

/// Identity of the occurrence a scheduled send is attempting, kept across
/// retries and crashes (GOWA `ContextWithSendMessageID` / `ContextWithPollSecret`).
#[derive(Debug, Clone)]
pub struct Pinned {
    pub message_id: String,
    pub poll_secret: Option<Vec<u8>>,
}

tokio::task_local! {
    /// Set while validating a request that is about to be scheduled: the send
    /// runs its own validation, then stops at the login check instead of sending.
    pub(crate) static DRY_RUN: ();
    /// Set while a scheduled occurrence is dispatched.
    pub(crate) static PINNED: Pinned;
}

pub(crate) const DRY_RUN_CODE: &str = "SCHEDULE_DRY_RUN";

/// What a dry run reports once validation has passed.
pub(crate) fn dry_run_ok() -> ApiError {
    ApiError::new(axum::http::StatusCode::ACCEPTED, DRY_RUN_CODE, "validated")
}

/// GOWA `MustLogin`.
pub(crate) fn must_login(device: &DeviceInstance) -> ApiResult<Arc<Client>> {
    if DRY_RUN.try_with(|()| ()).is_ok() {
        // Validation passed; scheduling does not need a live session.
        return Err(dry_run_ok());
    }
    let client = device.client().ok_or_else(ApiError::not_connected)?;
    if !client.is_socket_connected() {
        return Err(ApiError::not_connected());
    }
    if !client.is_logged_in() {
        return Err(ApiError::not_logged_in());
    }
    Ok(client)
}

/// GOWA `ValidateJidWithLogin` (minus `MustLogin`, done once per request):
/// parse, and map a known `@lid` to its phone JID. Since GOWA v10.6.0 this
/// never asks WhatsApp whether the number exists.
pub(crate) async fn resolve_recipient(client: &Client, raw: &str) -> ApiResult<Jid> {
    let parsed = parse_jid(raw).map_err(ApiError::internal)?;
    if parsed.is_lid()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&parsed.to_non_ad()).await
    {
        return Ok(Jid::pn(&*entry.phone_number));
    }
    Ok(parsed)
}

use std::sync::atomic::{AtomicBool, Ordering};

static EXACT_NUMBER: AtomicBool = AtomicBool::new(false);

/// Configure `WHATSAPP_SEND_EXACT_NUMBER` (GOWA v10.11.0).
pub fn set_exact_number(exact: bool) {
    EXACT_NUMBER.store(exact, Ordering::Relaxed);
}

pub(crate) fn exact_number() -> bool {
    EXACT_NUMBER.load(Ordering::Relaxed)
}

/// GOWA `resolveRecipient` for sends: [`resolve_recipient`], then, when
/// `lookup` is set, the number WhatsApp actually delivers to
/// ([`registered_recipient`]). WAHA mode sends without the lookup.
pub(crate) async fn send_recipient(client: &Client, raw: &str, lookup: bool) -> ApiResult<Jid> {
    let jid = resolve_recipient(client, raw).await?;
    if !lookup {
        return Ok(jid);
    }
    registered_recipient(client, &jid)
        .await
        .map_err(|e| match e {
            Lookup::NotOnWhatsApp(user) => ApiError::invalid_jid(not_on_whatsapp(&user)),
            Lookup::Failed(message) => ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "RECIPIENT_LOOKUP_FAILED",
                message,
            ),
        })
}

/// whatsmeow `ErrRecipientNotOnWhatsApp` wrapped as GOWA does.
fn not_on_whatsapp(user: &str) -> String {
    format!("recipient is not on WhatsApp: {user}")
}

/// Why [`registered_recipient`] gave no JID.
#[derive(Debug)]
pub(crate) enum Lookup {
    NotOnWhatsApp(String),
    Failed(String),
}

/// GOWA `registeredRecipient`: the phone JID WhatsApp delivers to. The lookup
/// also answers with the spelling the account registered (Brazil's ninth
/// digit, Mexico's 521 vs 52). A number with a known LID costs no lookup.
pub(crate) async fn registered_recipient(client: &Client, jid: &Jid) -> Result<Jid, Lookup> {
    if !jid::is_pn_user(jid) {
        return Ok(jid.clone());
    }
    let bare = Jid::pn(jid.user.trim_start_matches('+'));
    if bare.user.is_empty() {
        return Err(Lookup::NotOnWhatsApp(bare.user.to_string()));
    }
    if let Ok(Some(_)) = client.get_lid_pn_entry(&bare).await {
        return Ok(jid.clone());
    }
    let results = tokio::time::timeout(
        LOOKUP_TIMEOUT,
        client
            .contacts()
            .is_on_whatsapp(std::slice::from_ref(&bare)),
    )
    .await
    .map_err(|_| {
        Lookup::Failed(format!(
            "failed to check {} on WhatsApp: timed out",
            bare.user
        ))
    })?
    .map_err(|e| Lookup::Failed(format!("failed to check {} on WhatsApp: {e}", bare.user)))?;
    let found = results
        .into_iter()
        .filter(|r| r.is_registered)
        .find_map(|r| {
            r.pn_jid
                .filter(jid::is_pn_user)
                .or_else(|| jid::is_pn_user(&r.jid).then_some(r.jid))
        })
        .map(|found| found.to_non_ad())
        .ok_or_else(|| Lookup::NotOnWhatsApp(bare.user.to_string()))?;
    if exact_number() && found.user != bare.user {
        return Err(Lookup::NotOnWhatsApp(bare.user.to_string()));
    }
    Ok(found)
}

/// GOWA `ResolveOnWhatsapp` bounds each lookup at 10 s.
const LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// GOWA `mentionLookupBudget`: all mention lookups of one send share it.
const MENTION_LOOKUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// Text `@<digits>` mentions plus explicit ones (GOWA `resolveMentions`).
/// A mention only tags someone: with `lookup`, a number WhatsApp reports as
/// unregistered is dropped, but a failed or timed-out lookup keeps it as typed.
pub(crate) async fn resolve_mentions(
    client: &Client,
    text: &str,
    explicit: &[String],
    recipient: &Jid,
    lookup: bool,
) -> Vec<String> {
    static RE: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"@(\d+)").unwrap());
    let input: Vec<&str> = RE
        .captures_iter(text)
        .map(|cap| cap.get(1).map_or("", |m| m.as_str()))
        .chain(explicit.iter().map(String::as_str))
        .collect();
    let deadline = tokio::time::Instant::now() + MENTION_LOOKUP_BUDGET;
    let mut out: Vec<String> = Vec::new();
    let push = |jid: String, out: &mut Vec<String>| {
        if !out.contains(&jid) {
            out.push(jid);
        }
    };
    let mut seen: Vec<&str> = Vec::new();
    for mention in input {
        if seen.contains(&mention) {
            continue;
        }
        seen.push(mention);
        if mention == EVERYONE {
            if jid::is_group(recipient)
                && let Ok(meta) = client.groups().fetch_metadata(recipient).await
            {
                for p in meta.participants {
                    push(p.jid.to_string(), &mut out);
                }
            }
            continue;
        }
        let Ok(mut jid) = resolve_recipient(client, mention).await else {
            continue;
        };
        if lookup {
            match tokio::time::timeout_at(deadline, registered_recipient(client, &jid)).await {
                Ok(Ok(registered)) => jid = registered,
                Ok(Err(Lookup::NotOnWhatsApp(_))) => continue,
                Ok(Err(Lookup::Failed(_))) | Err(_) => {}
            }
        }
        push(jid.to_string(), &mut out);
    }
    out
}

/// GOWA `mergeReplyContext`: quote a stored message; unknown ids are ignored.
pub(crate) async fn merge_reply(
    device: &DeviceInstance,
    ci: &mut proto::ContextInfo,
    reply_id: Option<&str>,
    recipient: &Jid,
) {
    let Some(id) = reply_id.filter(|id| !id.is_empty()) else {
        return;
    };
    let quoted = match device
        .chats()
        .get_message(&device.storage_partition(), id)
        .await
    {
        Ok(Some(quoted)) => quoted,
        Ok(None) => {
            tracing::warn!(
                id,
                "reply message not found in storage, continuing without reply context"
            );
            return;
        }
        Err(error) => {
            tracing::warn!(id, %error, "error retrieving reply message, continuing without reply context");
            return;
        }
    };
    ci.stanza_id = Some(id.to_owned());
    ci.participant = Some(quoted.sender.clone());
    ci.quoted_message = MessageField::some(msgx::conversation(quoted.content.clone()));
    if quoted.chat_jid.ends_with("@g.us") && quoted.chat_jid != recipient.to_non_ad().to_string() {
        ci.remote_jid = Some(quoted.chat_jid.clone());
    }
}

/// Keys a request's stored chat is looked up under (GOWA `chatKeys`): an
/// `@lid` request reads its own row first, anything else the resolved JID.
pub(crate) fn chat_keys(requested: &str, resolved: &Jid) -> Vec<String> {
    let resolved = resolved.to_string();
    if requested.ends_with("@lid") {
        vec![requested.to_owned(), resolved]
    } else {
        vec![resolved, requested.to_owned()]
    }
}

/// GOWA `getDefaultEphemeralExpiration`: the timer stored for this chat.
pub(crate) async fn default_expiration(device: &DeviceInstance, keys: &[String]) -> u32 {
    match device
        .chats()
        .first_chat(&device.storage_partition(), keys)
        .await
    {
        Ok(Some(chat)) => chat.ephemeral_expiration.max(0) as u32,
        _ => 0,
    }
}

/// Go `time.Time.String()` for a UTC instant.
pub(crate) fn go_time_string(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%Y-%m-%d %H:%M:%S +0000 UTC").to_string()
}

pub async fn send_text(
    device: &DeviceInstance,
    mut req: MessageRequest,
    lookup: bool,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    validate_message(&req)?;
    let client = must_login(device)?;
    let recipient = send_recipient(&client, &req.phone, lookup).await?;
    if req.as_group_status {
        require_group_status_permission(&client, &recipient).await?;
    }

    let mut ci = proto::ContextInfo::default();
    if req.is_forwarded {
        ci.is_forwarded = Some(true);
        ci.forwarding_score = Some(100);
    }
    // An explicit 0 turns expiry off; no duration uses the chat's timer.
    ci.expiration = Some(match req.duration {
        Some(duration) => duration as u32,
        None => default_expiration(device, &chat_keys(&req.phone, &recipient)).await,
    });
    let mentions = resolve_mentions(&client, &req.message, &req.mentions, &recipient, lookup).await;
    if !mentions.is_empty() {
        ci.mentioned_jid = mentions;
    }
    merge_reply(device, &mut ci, req.reply_message_id.as_deref(), &recipient).await;
    // TODO(Fase 4): status reshare flag for `allow_reshare` on status@broadcast.

    let mut message = msgx::extended_text(req.message.clone(), ci);
    if let Some(ext) = message.extended_text_message.as_option_mut() {
        ext.background_argb = status_color(&req.background_color);
        ext.text_argb = status_color(&req.text_color);
        ext.font = status_font(&req.font);
    }
    if req.as_group_status {
        message = msgx::wrap_group_status(message);
    }
    let message_id = deliver(device, &client, &recipient, message, &req.message).await?;
    Ok(SendResponse {
        status: format!(
            "Message sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

/// Send, then store the message in chat storage (GOWA `wrapSendMessage`).
/// `text` is what GOWA stores as the content (body, caption, or a label for
/// media). A storage failure is logged; the message has already gone out.
pub(crate) async fn deliver(
    device: &DeviceInstance,
    client: &Client,
    recipient: &Jid,
    message: proto::Message,
    text: &str,
) -> ApiResult<String> {
    deliver_media(device, client, recipient, message, text, None).await
}

/// [`deliver`] for a media message: `handle` is the newsletter media handle
/// of its upload (whatsmeow `SendRequestExtra.MediaHandle`), sent as the
/// stanza's `media_id`. Other recipients ignore it.
pub(crate) async fn deliver_media(
    device: &DeviceInstance,
    client: &Client,
    recipient: &Jid,
    message: proto::Message,
    text: &str,
    handle: Option<&str>,
) -> ApiResult<String> {
    let pinned_id = PINNED
        .try_with(Clone::clone)
        .ok()
        .and_then(|pinned| crate::wa::sdk::MessageId::new(&pinned.message_id).ok());
    let account = device.jid();
    let attempt = Attempt::current();
    if let Some(attempt) = &attempt {
        attempt.reserve(recipient).await?;
    }
    let mut hold = device
        .reserve_send(client, recipient, pinned_id.as_ref().map(AsRef::as_ref))
        .await?;
    let reached = |stage| {
        if let Some(attempt) = &attempt {
            attempt.set(stage);
        }
    };
    reached(Stage::Dispatched);
    let pinned = pinned_id.as_ref().map(ToString::to_string);
    let sent = match handle.filter(|_| recipient.server == crate::wa::Server::Newsletter) {
        Some(handle) => crate::wa::newsletter::send(client, recipient, &message, handle, pinned_id)
            .await
            .map_err(|e| (Outcome::Uncertain { id: pinned }, ApiError::internal(e))),
        None => {
            let mut options = SendOptions::default();
            if let Some(id) = pinned_id {
                options = options.with_message_id(id);
            }
            let request = SendRequest::new(recipient, message.clone()).with_options(options);
            match client.send(request).await {
                Ok(sent) => Ok(sent.message_id.to_string()),
                Err(error) => {
                    let outcome = send_outcome(&error, pinned);
                    if outcome == Outcome::Unsent {
                        reached(Stage::Preparing);
                    }
                    Err((outcome, send_error(error)))
                }
            }
        }
    };
    let settle = |hold: &mut Option<Hold>, outcome| {
        if let Some(hold) = hold.take() {
            hold.finish(outcome);
        }
    };
    let message_id = match sent {
        Ok(id) => id,
        Err((outcome, error)) => {
            settle(&mut hold, outcome);
            return Err(error);
        }
    };
    if let Some(hold) = &mut hold {
        hold.dispatched(&message_id);
    }
    // whatsmeow waits for the server ack, so a nack (463 …) fails the request.
    // A Blast row is `sent` only once acknowledged, so it waits longer.
    let patience = if attempt.is_some() {
        BLAST_ACK_WAIT
    } else {
        ACK_WAIT
    };
    let verdict = device.acks.wait(&message_id, patience).await;
    let now = crate::device::now();
    settle(&mut hold, ack_outcome(&verdict, &message_id, now));
    if let Some(Some(code)) = verdict {
        reached(Stage::Refused);
        // 463 can come without a restriction event. A Blast stores the pause
        // together with its outcome.
        if code == "463"
            && attempt.is_none()
            && let Some(account) = &account
        {
            device
                .blasts()
                .pause_account(account, super::blast::REACHOUT_REASON)
                .await;
        }
        return Err(nack_error(&code));
    }
    if verdict.is_some() {
        reached(Stage::Accepted);
    }
    let own_jid = client
        .pn()
        .map(|pn| pn.to_non_ad())
        .or_else(|| device.jid().and_then(|j| parse_jid(&j).ok()));
    let own = own_jid.as_ref().map(Jid::to_string).unwrap_or_default();
    if let Err(error) = crate::device::store_sent(
        device.chats(),
        &device.storage_partition(),
        &own,
        recipient,
        &message_id,
        text,
        now,
        &message,
    )
    .await
    {
        tracing::warn!(id = %message_id, %error, "failed to store sent message");
    }
    if device.reports_sent()
        && let Some(sender) = own_jid
    {
        device.report_sent(sent_view(
            &message_id,
            recipient,
            sender,
            client.push_name(),
            now,
            message,
        ));
    }
    Ok(message_id)
}

/// An API-sent message seen the way a phone-sent one arrives: from us, in
/// the recipient's chat.
pub(crate) fn sent_view(
    id: &str,
    recipient: &Jid,
    sender: Jid,
    push_name: String,
    timestamp: i64,
    message: proto::Message,
) -> crate::events::IncomingMessage {
    crate::events::IncomingMessage {
        id: id.to_owned(),
        chat: recipient.to_non_ad(),
        sender,
        is_from_me: true,
        push_name,
        timestamp,
        verified_name: None,
        verified_level: None,
        is_business: false,
        sender_alt: None,
        admin_revoke: false,
        message: Arc::new(message),
    }
}

/// A WhatsApp message id for a send that must keep its identity.
pub(crate) async fn new_message_id(
    devices: &crate::device::DeviceManager,
    device_id: &str,
) -> String {
    if let Some(client) = devices.find(device_id).await.and_then(|d| d.client()) {
        return client.generate_message_id().to_string();
    }
    let mut random = [0u8; 9];
    random.copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..9]);
    let hex: String = random.iter().map(|b| format!("{b:02X}")).collect();
    format!("3EB0{hex}")
}

/// Stand-in for the server ack timestamp GOWA prints in `status`.
pub(crate) fn server_time() -> String {
    go_time_string(chrono::Utc::now())
}

/// Context shared by non-text sends: forwarded flag, and an expiration
/// only when `duration > 0` (GOWA media/contact/location/link).
pub(crate) fn base_context(is_forwarded: bool, duration: Option<i64>) -> proto::ContextInfo {
    let mut ci = proto::ContextInfo::default();
    if is_forwarded {
        ci.is_forwarded = Some(true);
        ci.forwarding_score = Some(100);
    }
    if let Some(d) = duration.filter(|d| *d > 0) {
        ci.expiration = Some(d as u32);
    }
    ci
}

/// How long a send waits for the server's verdict before assuming success.
pub(crate) const ACK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// whatsmeow's `defaultRequestTimeout` is 75 s; this leaves a Blast time to
/// record the outcome within its own budget.
const BLAST_ACK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// GOWA `ErrWaReachoutTimelock` text.
const REACHOUT_TIMELOCK: &str = "WhatsApp rejected this send with error 463 (reach-out timelock). This is WhatsApp's server-side anti-spam restriction on starting new chats and cannot be bypassed by the API. It usually means there is no prior conversation with this recipient, or the sending account is temporarily restricted from reaching new contacts. To get through: ask the recipient to message you first, reply within an already-established conversation, or open and send the chat once from the phone linked to this session, then reduce your sending rate and wait for the restriction to clear. Newly-linked or low-activity numbers are affected most.";

/// A server nack of a sent message: 463 → `WA_REACHOUT_TIMELOCK` (429), any
/// other code → whatsmeow's `server returned error N` (500).
pub(crate) fn nack_error(code: &str) -> ApiError {
    if code == "463" {
        return ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "WA_REACHOUT_TIMELOCK",
            REACHOUT_TIMELOCK,
        );
    }
    ApiError::internal(format!("server returned error {code}"))
}

/// What a server verdict means for send pacing. Silence is not a success:
/// it neither resets the breaker nor counts toward it.
pub(crate) fn ack_outcome(
    verdict: &Option<crate::device::acks::Verdict>,
    id: &str,
    at: i64,
) -> Outcome {
    let id = id.to_owned();
    match verdict {
        Some(None) => Outcome::Accepted { id, at },
        Some(Some(_)) => Outcome::Refused { id },
        None => Outcome::Uncertain { id: Some(id) },
    }
}

/// Whether a failed send can still have reached WhatsApp. Only errors the SDK
/// raises before writing the stanza give the allowance back.
pub(crate) fn send_outcome(error: &SendError, id: Option<String>) -> Outcome {
    use crate::wa::sdk::client::ClientError;
    match error {
        SendError::MessageRef(_)
        | SendError::InvalidSecret(_)
        | SendError::NotLoggedIn
        | SendError::Client(ClientError::NotConnected | ClientError::NotLoggedIn)
        | SendError::Iq(_)
        | SendError::InvalidRequest(_)
        | SendError::StatusRecipients(_)
        | SendError::NoRecipientDevice(_)
        | SendError::PrimaryDeviceRejected(_)
        | SendError::RequiredSenderKeyDistribution(_)
        | SendError::RecipientNoLid(_) => Outcome::Unsent,
        _ => Outcome::Uncertain { id },
    }
}

pub(crate) fn send_error(error: SendError) -> ApiError {
    match error {
        SendError::NotLoggedIn => ApiError::not_logged_in(),
        other => ApiError::internal(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(phone: &str, message: &str) -> MessageRequest {
        MessageRequest {
            phone: phone.into(),
            message: message.into(),
            ..Default::default()
        }
    }

    #[test]
    fn required_fields_like_ozzo() {
        assert_eq!(
            validate_message(&req("", "")).unwrap_err().message,
            "message: cannot be blank; phone: cannot be blank."
        );
        assert_eq!(
            validate_message(&req("628@s.whatsapp.net", ""))
                .unwrap_err()
                .message,
            "message: cannot be blank."
        );
    }

    #[test]
    fn local_number_rejected() {
        let err = validate_message(&req("0812@s.whatsapp.net", "hi")).unwrap_err();
        assert_eq!(err.code, "VALIDATION_ERROR");
        assert!(
            err.message
                .starts_with("phone number must be in international format")
        );
    }

    #[test]
    fn duration_whitelist() {
        let mut r = req("628@s.whatsapp.net", "hi");
        r.duration = Some(86_400);
        assert!(validate_message(&r).is_ok());
        r.duration = Some(5);
        assert!(validate_message(&r).is_err());
    }

    #[test]
    fn reshare_only_for_status() {
        let mut r = req("628@s.whatsapp.net", "hi");
        r.allow_reshare = true;
        assert!(validate_message(&r).is_err());
        r.phone = "status@broadcast".into();
        assert!(validate_message(&r).is_ok());
    }

    #[test]
    fn status_styling_matches_gowa() {
        let message = |r: &MessageRequest| validate_message(r).map_err(|e| e.message);
        let mut r = req("628@s.whatsapp.net", "hi");
        r.font = "fb_script".into();
        assert_eq!(
            message(&r).unwrap_err(),
            "text styling requires phone status@broadcast or as_group_status"
        );
        r.phone = "status@broadcast".into();
        assert!(message(&r).is_ok());
        r.background_color = "#12345G".into();
        assert_eq!(message(&r).unwrap_err(), "status colors must use #RRGGBB");
        r.background_color = "#1E6E4f".into();
        r.font = "comic".into();
        assert_eq!(message(&r).unwrap_err(), "unknown status font");
        assert_eq!(status_color("#1E6E4f"), Some(0xff1e_6e4f));
        assert_eq!(status_color(""), None);
        assert!(status_font("Courierprime_Bold").is_some());
    }

    #[test]
    fn mentions_validated() {
        let mut r = req("628@s.whatsapp.net", "hi");
        r.mentions = vec!["@everyone".into(), "628".into()];
        assert!(validate_message(&r).is_ok());
        r.mentions.push("0812".into());
        assert_eq!(
            validate_message(&r).unwrap_err().message,
            "mention 0812: phone number must be in international format"
        );
    }

    #[test]
    fn go_time_format() {
        let t = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        assert_eq!(go_time_string(t), "2023-11-14 22:13:20 +0000 UTC");
    }

    #[test]
    fn pacing_outcomes() {
        use crate::wa::sdk::{client::ClientError, wacore::socket::error::SocketError};

        assert_eq!(
            ack_outcome(&Some(None), "a", 7),
            Outcome::Accepted {
                id: "a".into(),
                at: 7
            }
        );
        assert_eq!(
            ack_outcome(&Some(Some("463".into())), "a", 7),
            Outcome::Refused { id: "a".into() }
        );
        let lost = Outcome::Uncertain {
            id: Some("a".into()),
        };
        assert_eq!(ack_outcome(&None, "a", 7), lost);
        let id = || Some("a".to_owned());
        assert_eq!(send_outcome(&SendError::NotLoggedIn, id()), Outcome::Unsent);
        // The socket closed under the send: it may have gone out.
        let closed = SendError::Client(ClientError::Socket(SocketError::SocketClosed));
        assert_eq!(send_outcome(&closed, id()), lost);
    }

    #[test]
    fn nack_463_is_reachout_timelock() {
        let e = nack_error("463");
        assert_eq!(e.status, axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(e.code, "WA_REACHOUT_TIMELOCK");
        assert!(
            e.message
                .starts_with("WhatsApp rejected this send with error 463")
        );
        let other = nack_error("479");
        assert_eq!(other.message, "server returned error 479");
    }
}
