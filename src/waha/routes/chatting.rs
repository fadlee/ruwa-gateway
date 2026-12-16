//! `📤 Chatting` (`/api/send*`, `/api/sendSeen`, typing, reactions) and the
//! number check (`/api/contacts/check-exists`, `/api/checkNumberStatus`).
//! Sends reuse the `ruwa rest` usecases; the session comes from the body
//! (`session`, default `default`).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::Query,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post, put},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Body, St};
use crate::{
    media::Upload,
    usecase::send::{
        self as gowa, AudioRequest, FileRequest, ImageRequest, MessageRequest, SendSettings,
        VideoRequest, poll::PollRequest,
    },
    wa::{jid::parse_jid, proto, sdk::protobuf::MessageField},
    waha::{
        error::{WahaError, WahaResult},
        ids,
        session::{Session, Waha},
    },
};
use axum::extract::State;

const DEFAULT_SESSION: &str = "default";
/// WAHA sends without checking the number first.
const SETTINGS: SendSettings = SendSettings {
    account_validation: false,
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/sendText", post(send_text).get(send_text_get))
        .route("/api/sendImage", post(send_image))
        .route("/api/sendFile", post(send_file))
        .route("/api/sendVoice", post(send_voice))
        .route("/api/sendVideo", post(send_video))
        .route("/api/sendLocation", post(send_location))
        .route("/api/sendContactVcard", post(send_contacts))
        .route("/api/sendPoll", post(send_poll))
        .route("/api/sendSeen", post(send_seen))
        .route("/api/startTyping", post(start_typing))
        .route("/api/stopTyping", post(stop_typing))
        .route("/api/reaction", put(reaction))
        .route("/api/contacts/check-exists", get(check_exists))
        .route("/api/checkNumberStatus", get(check_number_status))
}

fn session_name(raw: &Option<String>) -> &str {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SESSION)
}

fn require(fields: &[(&str, bool)]) -> WahaResult<()> {
    let missing: Vec<String> = fields
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| format!("{name} should not be empty"))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": missing, "error": "Bad Request"}),
        ))
    }
}

/// GOWS send response: the serialized id of the new message.
fn sent(session: &Session, chat_id: &str, message_id: &str) -> Json<Value> {
    let chat = ids::to_jid(chat_id);
    let me = session.device.jid().unwrap_or_default();
    Json(json!({
        "id": ids::build_message_id(&chat, message_id, true, ids::has_participant(&chat), &me),
        "_data": {"ID": message_id, "Chat": chat, "IsFromMe": true},
    }))
}

fn mention_numbers(mentions: &Option<Vec<String>>) -> Vec<String> {
    mentions
        .iter()
        .flatten()
        .map(|m| {
            if m == "all" || m == "@all" {
                "@everyone".to_owned()
            } else {
                m.split('@').next().unwrap_or_default().to_owned()
            }
        })
        .collect()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct TextRequest {
    session: Option<String>,
    chat_id: String,
    text: String,
    mentions: Option<Vec<String>>,
    #[serde(rename = "reply_to")]
    reply_to: Option<String>,
}

async fn text(waha: &Waha, req: TextRequest) -> WahaResult<Json<Value>> {
    require(&[
        ("chatId", !req.chat_id.is_empty()),
        ("text", !req.text.is_empty()),
    ])?;
    let session = waha.working(session_name(&req.session)).await?;
    let res = gowa::send_text(
        &session.device,
        MessageRequest {
            phone: ids::to_jid(&req.chat_id),
            message: req.text,
            reply_message_id: ids::bare_message_id(req.reply_to.as_deref()),
            mentions: mention_numbers(&req.mentions),
            ..Default::default()
        },
        SETTINGS.account_validation,
    )
    .await?;
    Ok(sent(&session, &req.chat_id, &res.message_id))
}

async fn send_text(State(waha): St, Body(req): Body<TextRequest>) -> WahaResult<Json<Value>> {
    text(&waha, req).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TextQuery {
    phone: String,
    text: String,
    session: Option<String>,
}

/// Deprecated `GET /api/sendText?phone=&text=&session=`.
async fn send_text_get(State(waha): St, Query(q): Query<TextQuery>) -> WahaResult<Json<Value>> {
    text(
        &waha,
        TextRequest {
            session: q.session,
            chat_id: q.phone,
            text: q.text,
            ..Default::default()
        },
    )
    .await
}

/// `RemoteFile` (`url`) or `BinaryFile` (`data`, base64).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileInput {
    mimetype: Option<String>,
    filename: Option<String>,
    url: Option<String>,
    data: Option<String>,
}

impl FileInput {
    /// `(upload, url)` as the GOWA usecases take them.
    fn split(self) -> WahaResult<(Option<Upload>, Option<String>)> {
        if let Some(data) = self.data.filter(|d| !d.is_empty()) {
            let payload = data
                .split_once(";base64,")
                .map_or(data.as_str(), |(_, b)| b);
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(payload.trim())
                .map_err(|e| WahaError::bad_request(format!("file.data must be base64: {e}")))?;
            return Ok((
                Some(Upload {
                    filename: self.filename.unwrap_or_else(|| "file".to_owned()),
                    content_type: self.mimetype.unwrap_or_default(),
                    bytes,
                }),
                None,
            ));
        }
        match self.url.filter(|u| !u.is_empty()) {
            Some(url) => Ok((None, Some(url))),
            None => Err(WahaError::bad_request("file.url or file.data is required")),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct MediaRequest {
    session: Option<String>,
    chat_id: String,
    file: Option<FileInput>,
    caption: Option<String>,
    mentions: Option<Vec<String>>,
    #[serde(rename = "reply_to")]
    reply_to: Option<String>,
    #[allow(dead_code)]
    convert: bool,
    #[allow(dead_code)]
    as_note: bool,
}

impl MediaRequest {
    async fn prepare(self, waha: &Waha) -> WahaResult<Prepared> {
        require(&[
            ("chatId", !self.chat_id.is_empty()),
            ("file", self.file.is_some()),
        ])?;
        let session = waha.working(session_name(&self.session)).await?;
        let (upload, url) = self.file.expect("checked").split()?;
        Ok(Prepared {
            session,
            phone: ids::to_jid(&self.chat_id),
            chat_id: self.chat_id,
            upload,
            url,
            caption: self.caption.unwrap_or_default(),
            reply: ids::bare_message_id(self.reply_to.as_deref()),
            mentions: mention_numbers(&self.mentions),
        })
    }
}

struct Prepared {
    session: Arc<Session>,
    chat_id: String,
    phone: String,
    upload: Option<Upload>,
    url: Option<String>,
    caption: String,
    reply: Option<String>,
    mentions: Vec<String>,
}

async fn send_image(State(waha): St, Body(req): Body<MediaRequest>) -> WahaResult<Json<Value>> {
    let p = req.prepare(&waha).await?;
    let res = gowa::send_image(
        &p.session.device,
        ImageRequest {
            phone: p.phone,
            caption: p.caption,
            reply_message_id: p.reply,
            mentions: p.mentions,
            image_url: p.url,
            compress: false,
            ..Default::default()
        },
        p.upload,
        SETTINGS,
    )
    .await?;
    Ok(sent(&p.session, &p.chat_id, &res.message_id))
}

async fn send_file(State(waha): St, Body(req): Body<MediaRequest>) -> WahaResult<Json<Value>> {
    let p = req.prepare(&waha).await?;
    let res = gowa::send_file(
        &p.session.device,
        FileRequest {
            phone: p.phone,
            caption: p.caption,
            reply_message_id: p.reply,
            mentions: p.mentions,
            file_url: p.url,
            ..Default::default()
        },
        p.upload,
        SETTINGS,
    )
    .await?;
    Ok(sent(&p.session, &p.chat_id, &res.message_id))
}

async fn send_voice(State(waha): St, Body(req): Body<MediaRequest>) -> WahaResult<Json<Value>> {
    let p = req.prepare(&waha).await?;
    let res = gowa::send_audio(
        &p.session.device,
        AudioRequest {
            phone: p.phone,
            reply_message_id: p.reply,
            audio_url: p.url,
            ptt: true,
            ..Default::default()
        },
        p.upload,
        SETTINGS,
    )
    .await?;
    Ok(sent(&p.session, &p.chat_id, &res.message_id))
}

async fn send_video(State(waha): St, Body(req): Body<MediaRequest>) -> WahaResult<Json<Value>> {
    let p = req.prepare(&waha).await?;
    let res = gowa::send_video(
        &p.session.device,
        VideoRequest {
            phone: p.phone,
            caption: p.caption,
            reply_message_id: p.reply,
            mentions: p.mentions,
            video_url: p.url,
            ..Default::default()
        },
        p.upload,
        SETTINGS,
    )
    .await?;
    Ok(sent(&p.session, &p.chat_id, &res.message_id))
}

/// Build-and-deliver for message kinds the GOWA usecases do not shape the
/// WAHA way (named locations, raw vCards).
async fn deliver(
    session: &Session,
    chat_id: &str,
    message: proto::Message,
    label: &str,
) -> WahaResult<Json<Value>> {
    let client = gowa::must_login(&session.device)?;
    let recipient =
        gowa::resolve_recipient(&client, &ids::to_jid(chat_id), SETTINGS.account_validation)
            .await?;
    let id = gowa::deliver(&session.device, &client, &recipient, message, label).await?;
    Ok(sent(session, chat_id, &id))
}

async fn reply_context(
    session: &Session,
    chat_id: &str,
    reply_to: Option<&str>,
) -> proto::ContextInfo {
    let mut ci = proto::ContextInfo::default();
    if let (Some(reply), Ok(recipient)) = (
        ids::bare_message_id(reply_to),
        parse_jid(&ids::to_jid(chat_id)),
    ) {
        gowa::merge_reply(&session.device, &mut ci, Some(&reply), &recipient).await;
    }
    ci
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LocationRequest {
    session: Option<String>,
    chat_id: String,
    latitude: Option<f64>,
    longitude: Option<f64>,
    title: Option<String>,
    #[serde(rename = "reply_to")]
    reply_to: Option<String>,
}

async fn send_location(
    State(waha): St,
    Body(req): Body<LocationRequest>,
) -> WahaResult<Json<Value>> {
    require(&[
        ("chatId", !req.chat_id.is_empty()),
        ("latitude", req.latitude.is_some()),
        ("longitude", req.longitude.is_some()),
    ])?;
    let session = waha.working(session_name(&req.session)).await?;
    let mut location = proto::message::LocationMessage::default();
    location.degrees_latitude = req.latitude;
    location.degrees_longitude = req.longitude;
    location.name = req.title.clone().filter(|t| !t.is_empty());
    let ci = reply_context(&session, &req.chat_id, req.reply_to.as_deref()).await;
    if ci != proto::ContextInfo::default() {
        location.context_info = MessageField::some(ci);
    }
    let mut message = proto::Message::default();
    message.location_message = MessageField::some(location);
    let label = format!(
        "📍 {}, {}",
        req.latitude.unwrap_or_default(),
        req.longitude.unwrap_or_default()
    );
    deliver(&session, &req.chat_id, message, &label).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ContactInput {
    full_name: String,
    organization: Option<String>,
    phone_number: String,
    whatsapp_id: Option<String>,
    vcard: Option<String>,
}

impl ContactInput {
    /// WAHA `toVcardV3`, or the given `vcard`.
    fn vcard(&self) -> String {
        if let Some(vcard) = self.vcard.as_deref().filter(|v| !v.is_empty()) {
            return vcard.to_owned();
        }
        let waid = self
            .whatsapp_id
            .clone()
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| {
                self.phone_number
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect()
            });
        let mut lines = vec![
            "BEGIN:VCARD".to_owned(),
            "VERSION:3.0".to_owned(),
            format!("FN:{}", self.full_name),
        ];
        if let Some(org) = self.organization.as_deref().filter(|o| !o.is_empty()) {
            lines.push(format!("ORG:{org};"));
        }
        lines.push(format!(
            "TEL;type=CELL;type=VOICE;waid={waid}:{}",
            self.phone_number
        ));
        lines.push("END:VCARD".to_owned());
        lines.join("\n")
    }

    fn display_name(&self) -> String {
        if !self.full_name.is_empty() {
            return self.full_name.clone();
        }
        self.vcard
            .as_deref()
            .and_then(|v| v.lines().find_map(|l| l.strip_prefix("FN:")))
            .unwrap_or_default()
            .to_owned()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ContactsRequest {
    session: Option<String>,
    chat_id: String,
    contacts: Vec<ContactInput>,
    #[serde(rename = "reply_to")]
    reply_to: Option<String>,
}

async fn send_contacts(
    State(waha): St,
    Body(req): Body<ContactsRequest>,
) -> WahaResult<Json<Value>> {
    require(&[
        ("chatId", !req.chat_id.is_empty()),
        ("contacts", !req.contacts.is_empty()),
    ])?;
    let session = waha.working(session_name(&req.session)).await?;
    let ci = reply_context(&session, &req.chat_id, req.reply_to.as_deref()).await;
    let cards: Vec<proto::message::ContactMessage> = req
        .contacts
        .iter()
        .map(|c| {
            let mut card = proto::message::ContactMessage::default();
            card.display_name = Some(c.display_name());
            card.vcard = Some(c.vcard());
            card
        })
        .collect();
    let mut message = proto::Message::default();
    let label = if cards.len() == 1 {
        let mut card = cards.into_iter().next().expect("one contact");
        let label = format!("👤 {}", card.display_name.clone().unwrap_or_default());
        if ci != proto::ContextInfo::default() {
            card.context_info = MessageField::some(ci);
        }
        message.contact_message = MessageField::some(card);
        label
    } else {
        let mut array = proto::message::ContactsArrayMessage::default();
        let label = format!("👥 {} contacts", cards.len());
        array.display_name = Some(label.clone());
        array.contacts = cards;
        if ci != proto::ContextInfo::default() {
            array.context_info = MessageField::some(ci);
        }
        message.contacts_array_message = MessageField::some(array);
        label
    };
    deliver(&session, &req.chat_id, message, &label).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PollInput {
    name: String,
    options: Vec<String>,
    multiple_answers: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PollBody {
    session: Option<String>,
    chat_id: String,
    poll: Option<PollInput>,
}

async fn send_poll(State(waha): St, Body(req): Body<PollBody>) -> WahaResult<Json<Value>> {
    require(&[
        ("chatId", !req.chat_id.is_empty()),
        ("poll", req.poll.is_some()),
    ])?;
    let session = waha.working(session_name(&req.session)).await?;
    let poll = req.poll.expect("checked");
    let max_answer = if poll.multiple_answers {
        poll.options.len() as i64
    } else {
        1
    };
    let res = gowa::poll::send_poll(
        &session.device,
        PollRequest {
            phone: ids::to_jid(&req.chat_id),
            question: poll.name,
            options: poll.options,
            max_answer,
            ..Default::default()
        },
        SETTINGS,
    )
    .await?;
    Ok(sent(&session, &req.chat_id, &res.message_id))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SeenRequest {
    session: Option<String>,
    chat_id: String,
    message_ids: Option<Vec<String>>,
    message_id: Option<String>,
    participant: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// WAHA `sendSeen`: the given ids, else the chat's incoming messages of the
/// last 7 days; `type: played` needs ids.
async fn send_seen(State(waha): St, Body(req): Body<SeenRequest>) -> WahaResult<impl IntoResponse> {
    require(&[("chatId", !req.chat_id.is_empty())])?;
    let played = req.kind.as_deref() == Some("played");
    let mut wanted: Vec<String> = req.message_ids.clone().unwrap_or_default();
    wanted.extend(req.message_id.clone());
    if played && wanted.is_empty() {
        return Err(WahaError::bad_request(
            "messageIds is required when type is 'played'",
        ));
    }
    let session = waha.working(session_name(&req.session)).await?;
    let client = gowa::must_login(&session.device)?;
    let chat_raw = ids::to_jid(&req.chat_id);
    let chat = parse_jid(&chat_raw).map_err(WahaError::bad_request)?;
    let is_group = ids::has_participant(&chat_raw);

    // (sender, ids) groups: group receipts name the author.
    let mut batches: Vec<(Option<String>, Vec<String>)> = Vec::new();
    let mut push = |sender: Option<String>, id: String| {
        let sender = if is_group { sender } else { None };
        match batches.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, list)) => list.push(id),
            None => batches.push((sender, vec![id])),
        }
    };
    if wanted.is_empty() {
        let since = crate::device::now() - 7 * 24 * 3600;
        // Chat storage keeps direct chats under the phone number; a `@lid`
        // chat id is looked up under its PN too.
        let mut keys = vec![chat.to_non_ad().to_string()];
        if let Ok(pn) = gowa::resolve_recipient(&client, &chat_raw, false).await {
            let pn = pn.to_non_ad().to_string();
            if !keys.contains(&pn) {
                keys.push(pn);
            }
        }
        for key in keys {
            let rows = session
                .device
                .chats()
                .list_messages(crate::storage::chat::MessageFilter {
                    device_id: session.device.storage_partition(),
                    chat_jid: key,
                    limit: 100,
                    start_time: Some(since),
                    is_from_me: Some(false),
                    ..Default::default()
                })
                .await
                .map_err(WahaError::internal)?;
            for row in rows {
                push(Some(row.message.sender.clone()), row.message.id.clone());
            }
        }
    } else {
        for raw in wanted {
            let key = ids::parse_message_id(&raw, true).map_err(WahaError::bad_request)?;
            let sender = key
                .participant
                .or_else(|| req.participant.as_deref().map(ids::to_jid));
            push(sender, key.id);
        }
    }
    for (sender, list) in batches {
        let sender = sender.and_then(|s| parse_jid(&s).ok());
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        let result = if played {
            client.mark_as_played(&chat, sender.as_ref(), &refs).await
        } else {
            client.mark_as_read(&chat, sender.as_ref(), &refs).await
        };
        result.map_err(WahaError::internal)?;
    }
    Ok((StatusCode::CREATED, Json(json!({}))))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ChatRequest {
    session: Option<String>,
    chat_id: String,
}

async fn typing(
    waha: &Waha,
    req: ChatRequest,
    start: bool,
) -> WahaResult<(StatusCode, Json<Value>)> {
    require(&[("chatId", !req.chat_id.is_empty())])?;
    let session = waha.working(session_name(&req.session)).await?;
    let client = gowa::must_login(&session.device)?;
    let chat = parse_jid(&ids::to_jid(&req.chat_id)).map_err(WahaError::bad_request)?;
    let chatstate = client.chatstate();
    let result = if start {
        chatstate.send_composing(&chat).await
    } else {
        chatstate.send_paused(&chat).await
    };
    result.map_err(WahaError::internal)?;
    Ok((StatusCode::CREATED, Json(json!({"result": true}))))
}

async fn start_typing(
    State(waha): St,
    Body(req): Body<ChatRequest>,
) -> WahaResult<impl IntoResponse> {
    typing(&waha, req, true).await
}

async fn stop_typing(
    State(waha): St,
    Body(req): Body<ChatRequest>,
) -> WahaResult<impl IntoResponse> {
    typing(&waha, req, false).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ReactionRequest {
    session: Option<String>,
    message_id: String,
    reaction: String,
}

/// `PUT /api/reaction`; an empty `reaction` removes it.
async fn reaction(State(waha): St, Body(req): Body<ReactionRequest>) -> WahaResult<Json<Value>> {
    require(&[("messageId", !req.message_id.is_empty())])?;
    let key = ids::parse_message_id(&req.message_id, false).map_err(WahaError::bad_request)?;
    let session = waha.working(session_name(&req.session)).await?;
    let client = gowa::must_login(&session.device)?;
    let chat_raw = key.remote_jid.clone().unwrap_or_default();
    let chat = parse_jid(&chat_raw).map_err(WahaError::bad_request)?;
    let mut wa_key = proto::MessageKey::default();
    wa_key.remote_jid = Some(chat.to_string());
    wa_key.id = Some(key.id.clone());
    wa_key.from_me = key.from_me;
    if key.from_me == Some(false) && ids::has_participant(&chat_raw) {
        wa_key.participant = key.participant.clone();
    }
    let res = client
        .send_reaction_raw(chat, wa_key, &req.reaction)
        .await
        .map_err(|e| WahaError::from(gowa::send_error(e)))?;
    Ok(Json(json!({"id": res.message_id.to_string()})))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CheckQuery {
    phone: String,
    session: Option<String>,
}

async fn check(waha: &Waha, q: CheckQuery) -> WahaResult<Json<Value>> {
    require(&[("phone", !q.phone.is_empty())])?;
    let session = waha.working(session_name(&q.session)).await?;
    let client = gowa::must_login(&session.device)?;
    let digits: String = q
        .phone
        .split('@')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let jid = crate::wa::Jid::pn(&digits);
    let results = client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(&jid))
        .await
        .map_err(WahaError::internal)?;
    let found = results.into_iter().find(|r| r.is_registered);
    Ok(Json(match found {
        Some(r) => {
            let chat = ids::to_cus(&r.jid.to_non_ad().to_string());
            json!({"numberExists": true, "chatId": chat, "pn": chat})
        }
        None => json!({"numberExists": false}),
    }))
}

async fn check_exists(State(waha): St, Query(q): Query<CheckQuery>) -> WahaResult<Json<Value>> {
    check(&waha, q).await
}

/// Deprecated alias of `/api/contacts/check-exists`.
async fn check_number_status(
    State(waha): St,
    Query(q): Query<CheckQuery>,
) -> WahaResult<Json<Value>> {
    check(&waha, q).await
}
