//! `🟢 Status` (`/api/{session}/status/*`): stories to `status@broadcast`,
//! after GOWS. With no `contacts` the audience follows the account's status
//! privacy like whatsmeow: the allow list, or every contact (minus the deny
//! list).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Body, St,
    chatting::{FileInput, sent},
    profile::chat_jid,
};
use crate::{
    media,
    usecase::send::{
        VideoBuild, audio_message, image_message, must_login, prepare_image, send_error,
        video_message,
    },
    wa::{
        Jid, proto,
        sdk::{Client, MessageId, StatusPrivacySetting, StatusSendOptions, protobuf::Enumeration},
    },
    waha::{
        error::{WahaError, WahaResult},
        ids,
        session::{Session, Waha},
    },
};

pub const BROADCAST: &str = "status@broadcast";

/// Recipient of status uploads (always encrypted, never a newsletter).
fn status_jid() -> crate::wa::Jid {
    BROADCAST.parse().expect("status@broadcast is a valid JID")
}
const DEFAULT_BACKGROUND: u32 = 0xFF38_B42F;

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/status/text", post(text))
        .route("/api/{session}/status/image", post(image))
        .route("/api/{session}/status/voice", post(voice))
        .route("/api/{session}/status/video", post(video))
        .route("/api/{session}/status/delete", post(delete))
        .route("/api/{session}/status/new-message-id", get(new_message_id))
}

/// `#RRGGBB` (opaque) or `#AARRGGBB` → ARGB.
pub fn argb(color: Option<&str>) -> u32 {
    let Some(hex) = color.map(|c| c.trim_start_matches('#')) else {
        return DEFAULT_BACKGROUND;
    };
    match (hex.len(), u32::from_str_radix(hex, 16)) {
        (6, Ok(rgb)) => 0xFF00_0000 | rgb,
        (8, Ok(argb)) => argb,
        _ => DEFAULT_BACKGROUND,
    }
}

/// Who sees the status: `contacts` as given, else the privacy setting.
pub fn audience(
    contacts: &[Jid],
    privacy: Option<(i32, Vec<String>)>,
    explicit: Option<Vec<Jid>>,
) -> (Vec<Jid>, StatusPrivacySetting) {
    if let Some(list) = explicit.filter(|l| !l.is_empty()) {
        return (list, StatusPrivacySetting::AllowList);
    }
    let parse = |list: &[String]| -> Vec<Jid> {
        list.iter()
            .filter_map(|j| j.parse::<Jid>().ok())
            .map(|j| j.to_non_ad())
            .collect()
    };
    match privacy {
        // ALLOW_LIST
        Some((0, list)) => (parse(&list), StatusPrivacySetting::AllowList),
        // DENY_LIST
        Some((1, list)) => {
            let denied = parse(&list);
            (
                contacts
                    .iter()
                    .filter(|c| !denied.contains(c))
                    .cloned()
                    .collect(),
                StatusPrivacySetting::DenyList,
            )
        }
        _ => (contacts.to_vec(), StatusPrivacySetting::Contacts),
    }
}

async fn recipients(
    session: &Session,
    client: &Client,
    contacts: &Option<Vec<String>>,
) -> WahaResult<(Vec<Jid>, StatusPrivacySetting)> {
    let explicit = match contacts.as_deref().filter(|c| !c.is_empty()) {
        Some(list) => Some(
            list.iter()
                .map(|c| chat_jid(c).map(|j| j.to_non_ad()))
                .collect::<WahaResult<Vec<_>>>()?,
        ),
        None => None,
    };
    let known = if explicit.is_some() {
        Vec::new()
    } else {
        let stored = session
            .device
            .chats()
            .all_contacts(&session.device.storage_partition())
            .await
            .map_err(WahaError::internal)?;
        crate::usecase::user::person_contacts(&stored)
            .into_iter()
            .filter_map(|(jid, _)| jid.parse::<Jid>().ok())
            .filter(|j| j.is_pn() || j.is_lid())
            .collect()
    };
    let privacy = client
        .status()
        .audience()
        .map(|p| (p.mode.map_or(2, |m| m.to_i32()), p.user_jid.clone()));
    let (mut list, setting) = audience(&known, privacy, explicit);
    // whatsmeow always adds the own account to a status audience.
    if let Some(own) = client.pn().map(|j| j.to_non_ad())
        && !list.contains(&own)
    {
        list.push(own);
    }
    Ok((list, setting))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StatusBody {
    id: Option<String>,
    contacts: Option<Vec<String>>,
    text: Option<String>,
    background_color: Option<String>,
    font: Option<i32>,
    caption: Option<String>,
    file: Option<FileInput>,
}

impl StatusBody {
    fn options(&self, setting: StatusPrivacySetting) -> WahaResult<StatusSendOptions> {
        let mut options = StatusSendOptions::default().with_privacy(setting);
        if let Some(id) = ids::bare_message_id(self.id.as_deref()) {
            options = options.with_message_id(
                MessageId::new(&id).map_err(|e| WahaError::bad_request(e.to_string()))?,
            );
        }
        Ok(options)
    }
}

fn missing(fields: &[&str]) -> WahaError {
    WahaError::object(
        StatusCode::BAD_REQUEST,
        json!({
            "statusCode": 400,
            "message": fields.iter().map(|f| format!("{f} should not be empty")).collect::<Vec<_>>(),
            "error": "Bad Request",
        }),
    )
}

/// Post `message` as a status; the response is GOWS `messageResponse`.
async fn post_status(
    session: &Session,
    client: &Client,
    body: &StatusBody,
    message: proto::Message,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let (list, setting) = recipients(session, client, &body.contacts).await?;
    let result = client
        .status()
        .send_raw(message, &list, body.options(setting)?)
        .await
        .map_err(send_error)?;
    Ok((
        StatusCode::CREATED,
        sent(session, BROADCAST, result.message_id.as_ref()),
    ))
}

async fn text(
    State(waha): St,
    Path(name): Path<String>,
    Body(body): Body<StatusBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let text = body.text.clone().filter(|t| !t.is_empty());
    let Some(text) = text else {
        return Err(missing(&["text"]));
    };
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let mut t = proto::message::ExtendedTextMessage::default();
    t.text = Some(text);
    t.background_argb = Some(argb(body.background_color.as_deref()));
    t.font = Some(
        proto::message::extended_text_message::FontType::from_i32(body.font.unwrap_or(0))
            .unwrap_or(proto::message::extended_text_message::FontType::SYSTEM),
    );
    let mut message = proto::Message::default();
    message.extended_text_message = crate::wa::sdk::protobuf::MessageField::some(t);
    post_status(&session, &client, &body, message).await
}

async fn file_of(body: &mut StatusBody, max: usize) -> WahaResult<media::Upload> {
    match body.file.take() {
        Some(file) => file.load(max).await,
        None => Err(missing(&["file"])),
    }
}

async fn image(
    State(waha): St,
    Path(name): Path<String>,
    Body(mut body): Body<StatusBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    if body.file.is_none() {
        return Err(missing(&["file"]));
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let raw = file_of(&mut body, media::MAX_IMAGE_SIZE).await?;
    let prepared = prepare_image(raw, false, false).await?;
    let caption = body.caption.clone().unwrap_or_default();
    let built = image_message(
        &client,
        &status_jid(),
        prepared,
        &caption,
        Default::default(),
    )
    .await?;
    post_status(&session, &client, &body, built.message).await
}

async fn voice(
    State(waha): St,
    Path(name): Path<String>,
    Body(mut body): Body<StatusBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    if body.file.is_none() {
        return Err(missing(&["file"]));
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let raw = file_of(&mut body, media::MAX_FILE_SIZE).await?;
    let mut built = audio_message(&client, &status_jid(), raw, true, Default::default()).await?;
    if let Some(audio) = built.message.audio_message.as_option_mut() {
        audio.background_argb = Some(argb(body.background_color.as_deref()));
    }
    post_status(&session, &client, &body, built.message).await
}

async fn video(
    State(waha): St,
    Path(name): Path<String>,
    Body(mut body): Body<StatusBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    if body.file.is_none() {
        return Err(missing(&["file"]));
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let raw = file_of(&mut body, media::MAX_VIDEO_SIZE).await?;
    let caption = body.caption.clone().unwrap_or_default();
    let built = video_message(
        &client,
        &status_jid(),
        raw,
        VideoBuild {
            compress: false,
            hd: false,
            caption: &caption,
            gif_playback: false,
        },
        Default::default(),
    )
    .await?;
    post_status(&session, &client, &body, built.message).await
}

/// `POST /status/delete` `{id, contacts}`: revoke a posted status.
async fn delete(
    State(waha): St,
    Path(name): Path<String>,
    Body(body): Body<StatusBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let Some(id) = ids::bare_message_id(body.id.as_deref()) else {
        return Err(missing(&["id"]));
    };
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let (list, setting) = recipients(&session, &client, &body.contacts).await?;
    let message_id = MessageId::new(&id).map_err(|e| WahaError::bad_request(e.to_string()))?;
    let result = client
        .status()
        .revoke(
            message_id,
            &list,
            StatusSendOptions::default().with_privacy(setting),
        )
        .await
        .map_err(send_error)?;
    Ok((
        StatusCode::CREATED,
        sent(&session, BROADCAST, result.message_id.as_ref()),
    ))
}

/// `GET /status/new-message-id` → `{id}`.
async fn new_message_id(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    Ok(Json(
        json!({"id": client.generate_message_id().to_string()}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_and_audience() {
        assert_eq!(argb(Some("#38b42f")), 0xFF38_B42F);
        assert_eq!(argb(Some("#8038b42f")), 0x8038_B42F);
        assert_eq!(argb(Some("nope")), DEFAULT_BACKGROUND);
        assert_eq!(argb(None), DEFAULT_BACKGROUND);
        let a: Jid = "1@s.whatsapp.net".parse().unwrap();
        let b: Jid = "2@s.whatsapp.net".parse().unwrap();
        let contacts = vec![a.clone(), b.clone()];
        let (list, s) = audience(&contacts, None, None);
        assert_eq!((list.len(), s), (2, StatusPrivacySetting::Contacts));
        let (list, s) = audience(&contacts, Some((1, vec![b.to_string()])), None);
        assert_eq!((list, s), (vec![a.clone()], StatusPrivacySetting::DenyList));
        let (list, s) = audience(&contacts, Some((0, vec![b.to_string()])), None);
        assert_eq!(
            (list, s),
            (vec![b.clone()], StatusPrivacySetting::AllowList)
        );
        let (list, s) = audience(&contacts, Some((2, vec![])), Some(vec![a.clone()]));
        assert_eq!((list, s), (vec![a], StatusPrivacySetting::AllowList));
    }
}
