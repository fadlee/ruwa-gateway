//! Message forward (`POST /message/{id}/forward`) and scheduled-forward validation.

use serde::{Deserialize, Serialize};

use super::{GenericResponse, require};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    storage::chat::Message,
    usecase::send::server_time,
    wa::{
        Jid, jid, message as msgx, proto,
        sdk::{prelude::Client, protobuf::MessageField},
    },
};

const FORWARDABLE_MEDIA: [&str; 7] = [
    "image",
    "video",
    "video_note",
    "audio",
    "ptt",
    "document",
    "sticker",
];
const UNSUPPORTED_FORWARD: &str = "unsupported message type for forward";

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ForwardRequest {
    /// Set from the path (GOWA `request.MessageID = c.Params("message_id")`);
    /// kept so a scheduled forward can be sent later from its payload alone.
    pub message_id: String,
    pub phone: String,
    pub duration: Option<i64>,
    pub force_reupload: bool,
}

fn is_forward_media(m: &Message) -> bool {
    FORWARDABLE_MEDIA.contains(&m.media_type.as_str())
}

/// Media is uploaded again only on request, or for a newsletter, which needs
/// an unencrypted upload and its handle.
fn needs_reupload(m: &Message, recipient: &Jid, force: bool) -> bool {
    is_forward_media(m) && (force || recipient.server == crate::wa::Server::Newsletter)
}

/// Checks run before a forward is scheduled and again when it falls due
/// (GOWA `validateScheduledForward`): a forward that can never be sent is
/// rejected now, and one whose source was deleted meanwhile fails for good.
pub async fn validate_scheduled_forward(
    device: &DeviceInstance,
    req: &ForwardRequest,
) -> ApiResult<()> {
    use crate::usecase::send::{validate_duration, validate_phone_number};

    require(&[("message_id", &req.message_id), ("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_duration(req.duration)?;
    let message = device
        .chats()
        .get_message(&device.storage_partition(), &req.message_id)
        .await
        .map_err(|e| ApiError::internal(format!("failed to load message {}: {e}", req.message_id)))?
        .ok_or_else(|| {
            ApiError::validation(format!("message with ID {} not found", req.message_id))
        })?;
    if !is_forwardable(&message) {
        return Err(ApiError::validation(UNSUPPORTED_FORWARD));
    }
    Ok(())
}

/// GOWA `IsForwardableStorageMessage`: media, or plain text that is not a
/// contact/location summary.
pub fn is_forwardable(m: &Message) -> bool {
    if m.media_type == "call" {
        return false;
    }
    if is_forward_media(m) {
        return true;
    }
    if !m.media_type.is_empty() {
        return false;
    }
    let text = m.content.trim();
    !text.is_empty()
        && !text.starts_with("Contact:")
        && !text.starts_with("Contacts:")
        && !text.contains("https://maps.google.com/?q=")
}

/// GOWA `forwardStoredContent`.
pub(super) fn forward_content(m: &Message) -> String {
    if !m.content.is_empty() {
        return m.content.clone();
    }
    match m.media_type.as_str() {
        "image" => "🖼️ Image",
        "video" | "video_note" => "🎬 Video",
        "audio" | "ptt" => "🎵 Audio",
        "document" => "📄 Document",
        "sticker" => "🎨 Sticker",
        _ => "",
    }
    .to_owned()
}

/// GOWA `ResolveMediaDirectPath`: stored path, else the request URI of a
/// legacy full media URL.
pub fn resolve_direct_path(direct_path: &str, url: &str) -> String {
    let direct = direct_path.trim();
    if !direct.is_empty() {
        return direct.to_owned();
    }
    match reqwest::Url::parse(url.trim()) {
        Ok(u) => match u.query() {
            Some(q) => format!("{}?{q}", u.path()),
            None => u.path().to_owned(),
        },
        Err(_) => String::new(),
    }
}

/// GOWA `defaultStoredMediaMimeType` (audio left to sniffing).
pub(super) fn stored_mime(media_type: &str, filename: &str) -> String {
    match media_type {
        "image" => "image/jpeg".into(),
        "video" | "video_note" => "video/mp4".into(),
        "sticker" => "image/webp".into(),
        "document" => {
            let guessed = mime_guess::from_path(filename).first_raw();
            guessed.unwrap_or("application/octet-stream").into()
        }
        _ => String::new(),
    }
}

/// GOWA `defaultForwardMimeType`.
fn forward_mime(m: &Message) -> String {
    match m.media_type.as_str() {
        "audio" => "audio/mpeg".into(),
        "ptt" => "audio/ogg; codecs=opus".into(),
        other => stored_mime(other, &m.filename),
    }
}

/// Media references of a forward: the stored ones, or a fresh upload.
struct MediaRefs {
    url: String,
    direct_path: String,
    media_key: Option<Vec<u8>>,
    file_sha256: Option<Vec<u8>>,
    file_enc_sha256: Option<Vec<u8>>,
    file_length: u64,
}

impl MediaRefs {
    fn stored(m: &Message) -> Self {
        Self {
            url: m.url.clone(),
            direct_path: resolve_direct_path(&m.direct_path, &m.url),
            media_key: m.media_key.clone(),
            file_sha256: m.file_sha256.clone(),
            file_enc_sha256: m.file_enc_sha256.clone(),
            file_length: m.file_length.max(0) as u64,
        }
    }

    /// A fresh upload; a newsletter upload has no encryption fields.
    fn uploaded(u: &crate::wa::media::Uploaded) -> Self {
        Self {
            url: u.url.clone(),
            direct_path: u.direct_path.clone(),
            media_key: u.encryption.as_ref().map(|e| e.media_key.clone()),
            file_sha256: Some(u.file_sha256.clone()),
            file_enc_sha256: u.encryption.as_ref().map(|e| e.file_enc_sha256.clone()),
            file_length: u.file_length,
        }
    }
}

/// GOWA `BuildForwardMessageFromStorage` / `BuildDownloadableMessage`:
/// a media message carrying `refs`. `ci` and `caption` are only set when given.
fn media_message(
    m: &Message,
    refs: &MediaRefs,
    mime: &str,
    caption: Option<&str>,
    ci: Option<&proto::ContextInfo>,
) -> ApiResult<proto::Message> {
    macro_rules! fill {
        ($x:expr) => {{
            $x.url = Some(refs.url.clone());
            $x.direct_path = Some(refs.direct_path.clone());
            $x.media_key = refs.media_key.clone();
            $x.file_sha256 = refs.file_sha256.clone();
            $x.file_enc_sha256 = refs.file_enc_sha256.clone();
            $x.file_length = Some(refs.file_length);
            if !mime.is_empty() {
                $x.mimetype = Some(mime.to_owned());
            }
            if let Some(ci) = ci {
                $x.context_info = MessageField::some(ci.clone());
            }
        }};
    }
    let mut msg = proto::Message::default();
    match m.media_type.as_str() {
        "image" => {
            let mut x = proto::message::ImageMessage::default();
            fill!(x);
            x.caption = caption.map(str::to_owned);
            msg.image_message = MessageField::some(x);
        }
        "video" | "video_note" => {
            let mut x = proto::message::VideoMessage::default();
            fill!(x);
            x.caption = caption.map(str::to_owned);
            if m.media_type == "video_note" {
                msg.ptv_message = MessageField::some(x);
            } else {
                msg.video_message = MessageField::some(x);
            }
        }
        "audio" | "ptt" => {
            let mut x = proto::message::AudioMessage::default();
            fill!(x);
            if m.media_type == "ptt" {
                x.ptt = Some(true);
            }
            msg.audio_message = MessageField::some(x);
        }
        "document" => {
            let mut x = proto::message::DocumentMessage::default();
            fill!(x);
            x.file_name = Some(m.filename.clone());
            x.caption = caption.map(str::to_owned);
            msg.document_message = MessageField::some(x);
        }
        "sticker" => {
            let mut x = proto::message::StickerMessage::default();
            fill!(x);
            msg.sticker_message = MessageField::some(x);
        }
        _ => return Err(ApiError::validation(UNSUPPORTED_FORWARD)),
    }
    Ok(msg)
}

pub(super) fn forward_message(
    m: &Message,
    duration: Option<i64>,
    upload: Option<(&crate::wa::media::Uploaded, &str)>,
) -> ApiResult<proto::Message> {
    let mut ci = proto::ContextInfo::default();
    ci.is_forwarded = Some(true);
    ci.forwarding_score = Some(100);
    if let Some(d) = duration.filter(|d| *d > 0) {
        ci.expiration = Some(d as u32);
    }
    if m.media_type.is_empty() {
        return Ok(msgx::extended_text(m.content.clone(), ci));
    }
    let (refs, mut mime) = match upload {
        Some((u, mime)) => (MediaRefs::uploaded(u), mime.to_owned()),
        None => {
            let refs = MediaRefs::stored(m);
            if refs.direct_path.is_empty() && refs.url.is_empty() {
                return Err(ApiError::internal(format!(
                    "message {} has no media references",
                    m.id
                )));
            }
            (refs, String::new())
        }
    };
    if mime.is_empty() {
        mime = forward_mime(m);
    }
    if m.media_type == "ptt" && mime == "audio/ogg" {
        mime = "audio/ogg; codecs=opus".into();
    }
    media_message(m, &refs, &mime, Some(&m.content), Some(&ci))
}

/// A stored media message as a downloadable proto (no context), `None`
/// without media references.
pub fn downloadable_message(m: &Message) -> Option<proto::Message> {
    let refs = MediaRefs::stored(m);
    if m.media_type.is_empty() || (refs.direct_path.is_empty() && refs.url.is_empty()) {
        return None;
    }
    let mut mime = forward_mime(m);
    if m.media_type == "ptt" && mime == "audio/ogg" {
        mime = "audio/ogg; codecs=opus".into();
    }
    media_message(m, &refs, &mime, None, None).ok()
}

/// Download a stored message's media (GOWA `ExtractMedia`), returning the
/// bytes and MIME type. Expired media is not re-requested from the phone yet.
pub(super) async fn download_stored(client: &Client, m: &Message) -> ApiResult<(Vec<u8>, String)> {
    use crate::wa::sdk::download::{DownloadLimits, Downloadable};

    let direct_path = resolve_direct_path(&m.direct_path, &m.url);
    if m.media_type.is_empty() || direct_path.is_empty() {
        return Err(ApiError::internal(format!(
            "message {} does not contain downloadable media",
            m.id
        )));
    }
    if m.file_length as u64 > crate::media::MAX_DOWNLOAD_SIZE {
        return Err(ApiError::internal(format!(
            "failed to download media: file size exceeds the maximum limit of {} bytes",
            crate::media::MAX_DOWNLOAD_SIZE
        )));
    }
    let mime = stored_mime(&m.media_type, &m.filename);
    let msg = media_message(m, &MediaRefs::stored(m), &mime, None, None)
        .map_err(|_| ApiError::internal(format!("unsupported media type: {}", m.media_type)))?;
    let source: &dyn Downloadable = if let Some(x) = msg.image_message.as_option() {
        x
    } else if let Some(x) = msg.video_message.as_option() {
        x
    } else if let Some(x) = msg.ptv_message.as_option() {
        x
    } else if let Some(x) = msg.audio_message.as_option() {
        x
    } else if let Some(x) = msg.document_message.as_option() {
        x
    } else if let Some(x) = msg.sticker_message.as_option() {
        x
    } else {
        return Err(ApiError::internal(format!(
            "unsupported media type: {}",
            m.media_type
        )));
    };
    let bytes = client
        .download(source, DownloadLimits::default())
        .await
        .map_err(|e| ApiError::internal(format!("failed to download media: {e}")))?;
    if bytes.len() as u64 > crate::media::MAX_DOWNLOAD_SIZE {
        return Err(ApiError::internal(format!(
            "failed to download media: file size exceeds the maximum limit of {} bytes",
            crate::media::MAX_DOWNLOAD_SIZE
        )));
    }
    let mime = if mime.is_empty() {
        crate::media::detect_mime(&bytes, &m.filename)
    } else {
        mime
    };
    Ok((bytes, mime))
}

/// GOWA `reuploadForwardMessage`: the message and the newsletter media
/// handle of the upload.
async fn reupload_forward(
    client: &Client,
    recipient: &Jid,
    m: &Message,
    duration: Option<i64>,
) -> ApiResult<(proto::Message, Option<String>)> {
    use crate::wa::sdk::download::MediaType;

    let (bytes, mime) = download_stored(client, m).await.map_err(|e| {
        ApiError::internal(format!(
            "failed to download media for re-upload: {}",
            e.message
        ))
    })?;
    let kind = match m.media_type.as_str() {
        "image" | "sticker" => MediaType::Image,
        "video" | "video_note" => MediaType::Video,
        "audio" | "ptt" => MediaType::Audio,
        "document" => MediaType::Document,
        other => {
            return Err(ApiError::internal(format!(
                "unsupported media type: {other}"
            )));
        }
    };
    let uploaded = crate::usecase::send::upload(client, bytes, kind, recipient)
        .await
        .map_err(|mut e| {
            e.message = format!("failed to re-upload media: {}", e.message);
            e
        })?;
    let message = forward_message(m, duration, Some((&uploaded, &mime)))?;
    Ok((message, uploaded.handle))
}

/// GOWA `SendForward`: resend a stored message, marked forwarded. Media is
/// relayed from the same CDN blob unless [`needs_reupload`].
pub async fn forward(
    device: &DeviceInstance,
    message_id: &str,
    mut req: ForwardRequest,
    lookup: bool,
) -> ApiResult<GenericResponse> {
    use crate::usecase::send::{
        chat_keys, default_expiration, deliver_media, must_login, send_recipient,
        validate_duration, validate_phone_number,
    };

    req.phone = jid::sanitize_phone(&req.phone);
    require(&[("message_id", message_id), ("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_duration(req.duration)?;

    let message = device
        .chats()
        .get_message(&device.storage_partition(), message_id)
        .await
        .map_err(|e| ApiError::internal(format!("failed to load message {message_id}: {e}")))?
        .ok_or_else(|| ApiError::internal(format!("message with ID {message_id} not found")))?;
    if !is_forwardable(&message) {
        return Err(ApiError::validation(UNSUPPORTED_FORWARD));
    }
    let client = must_login(device)?;
    let recipient = send_recipient(&client, &req.phone, lookup).await?;
    let duration = match req.duration {
        Some(d) => Some(d),
        None => Some(default_expiration(device, &chat_keys(&req.phone, &recipient)).await as i64)
            .filter(|d| *d != 0),
    };
    let content = forward_content(&message);

    let (msg, handle) = if needs_reupload(&message, &recipient, req.force_reupload) {
        reupload_forward(&client, &recipient, &message, duration).await?
    } else {
        (forward_message(&message, duration, None)?, None)
    };
    // Send once: another try after a lost ack could deliver it twice.
    let sent = deliver_media(
        device,
        &client,
        &recipient,
        msg,
        &content,
        handle.as_deref(),
    )
    .await?;
    Ok(GenericResponse {
        message_id: sent,
        status: format!(
            "Message forwarded to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reupload_only_when_forced_or_for_a_newsletter() {
        let message = |media_type: &str| Message {
            media_type: media_type.into(),
            ..Default::default()
        };
        let user: Jid = "628222@s.whatsapp.net".parse().unwrap();
        let channel: Jid = "120363000000000042@newsletter".parse().unwrap();
        for (media_type, recipient, force, expected) in [
            ("image", &user, false, false),
            ("image", &user, true, true),
            ("image", &channel, false, true),
            ("", &user, true, false),
            ("", &channel, false, false),
        ] {
            assert_eq!(
                needs_reupload(&message(media_type), recipient, force),
                expected,
                "{media_type:?} to {recipient}, force {force}"
            );
        }
    }
}
