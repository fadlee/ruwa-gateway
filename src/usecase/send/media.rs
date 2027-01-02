//! Media sends (GOWA `SendImage`, `SendFile`, `SendVideo`, `SendAudio`) and
//! shared media helpers.

use std::path::Path;

use serde::Deserialize;

use super::{
    SendResponse, base_context, deliver_media, merge_reply, must_login,
    require_group_status_permission, required, resolve_mentions, send_recipient, server_time,
    validate_allow_reshare, validate_duration, validate_group_status, validate_mentions,
    validate_phone_number,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    media::{self, Upload, fetch, ffmpeg},
    wa::{
        self as wa, jid,
        media::Uploaded,
        proto,
        sdk::{
            self,
            download::MediaType,
            media::{AudioOptions, DocumentOptions, ImageOptions, VideoOptions},
            prelude::Client,
            upload::UploadOptions,
        },
    },
};

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ImageRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub caption: String,
    pub reply_message_id: Option<String>,
    pub mentions: Vec<String>,
    pub image_url: Option<String>,
    pub view_once: bool,
    /// GOWA presets `Compress = true` before binding.
    #[serde(default = "yes")]
    pub compress: bool,
    pub hd: bool,
    pub allow_reshare: bool,
    pub as_group_status: bool,
}

impl Default for ImageRequest {
    fn default() -> Self {
        Self {
            phone: String::new(),
            duration: None,
            is_forwarded: false,
            caption: String::new(),
            reply_message_id: None,
            mentions: Vec::new(),
            image_url: None,
            view_once: false,
            compress: true,
            hd: false,
            allow_reshare: false,
            as_group_status: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct FileRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub file_url: Option<String>,
    pub caption: String,
    pub reply_message_id: Option<String>,
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct VideoRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub caption: String,
    pub reply_message_id: Option<String>,
    pub mentions: Vec<String>,
    pub view_once: bool,
    pub compress: bool,
    pub hd: bool,
    pub gif_playback: bool,
    pub as_note: bool,
    pub video_url: Option<String>,
    pub allow_reshare: bool,
    pub as_group_status: bool,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct AudioRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub audio_url: Option<String>,
    pub reply_message_id: Option<String>,
    pub ptt: bool,
}

/// Request-scoped settings the usecases need.
#[derive(Debug, Clone, Copy)]
pub struct SendSettings {
    /// Look the recipient up on WhatsApp before sending (GOWA
    /// `registeredRecipient`); WAHA mode sends as typed.
    pub lookup_recipient: bool,
    /// Media URLs follow GOWA `httpURL` (v10.5.0): user information only
    /// over HTTPS. WAHA mode accepts any HTTP(S) URL.
    pub strict_urls: bool,
}

impl SendSettings {
    /// `ruwa gowa`: every send resolves the registered number (GOWA v10.6.0+).
    pub const GOWA: Self = Self {
        lookup_recipient: true,
        strict_urls: true,
    };
}

pub(crate) fn is_url(s: &str) -> bool {
    reqwest::Url::parse(s)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

/// GOWA `httpURL` (v10.5.0): an HTTP(S) URL whose user information, if any,
/// travels over HTTPS only.
pub(crate) fn is_http_url(s: &str) -> bool {
    is_url(s)
        && (s
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            || !has_userinfo(s))
}

/// Whether the authority of `scheme://authority/...` carries `user@`
/// (Go `url.URL.User != nil`, an empty `@` included).
fn has_userinfo(s: &str) -> bool {
    let rest = s.split_once("://").map_or(s, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority.contains('@')
}

/// `either <File> or <FileURL> must be provided` + URL checks.
fn validate_source(
    file: Option<&Upload>,
    url: Option<&str>,
    file_label: &str,
    url_label: &str,
    strict: bool,
) -> ApiResult<()> {
    if file.is_none() && url.is_none_or(str::is_empty) {
        return Err(ApiError::validation(format!(
            "either {file_label} or {url_label} must be provided"
        )));
    }
    if let Some(url) = url {
        if url.is_empty() {
            return Err(ApiError::validation(format!("{url_label} cannot be empty")));
        }
        let valid = if strict {
            is_http_url(url)
        } else {
            is_url(url)
        };
        if !valid {
            return Err(ApiError::validation(format!(
                "{url_label} must be a valid URL"
            )));
        }
    }
    Ok(())
}

/// humanize.Bytes for the GOWA size messages (SI units).
fn human_bytes(n: usize) -> String {
    format!("{} MB", n / 1_000_000)
}

pub(super) async fn source(
    file: Option<Upload>,
    url: Option<&str>,
    max: usize,
    what: &str,
) -> ApiResult<Upload> {
    if let Some(url) = url.filter(|u| !u.is_empty()) {
        return fetch::download(url, max)
            .await
            .map_err(|e| ApiError::internal(format!("failed to download {what} from URL: {e}")));
    }
    file.ok_or_else(|| ApiError::internal(format!("{what} is missing")))
}

/// Validate, log in, and resolve the recipient (common prologue).
pub(super) async fn prologue(
    device: &DeviceInstance,
    phone: &str,
    settings: SendSettings,
) -> ApiResult<(std::sync::Arc<Client>, sdk::Jid)> {
    let client = must_login(device)?;
    let recipient = send_recipient(&client, phone, settings.lookup_recipient).await?;
    Ok((client, recipient))
}

/// Upload media for `recipient` (GOWA `uploadMediaForRecipient`): newsletters
/// get an unencrypted upload with a media handle, everyone else the usual
/// encrypted one.
pub(crate) async fn upload(
    client: &Client,
    bytes: Vec<u8>,
    kind: MediaType,
    recipient: &sdk::Jid,
) -> ApiResult<Uploaded> {
    let uploaded = if recipient.server == crate::wa::Server::Newsletter {
        wa::newsletter::upload(client, bytes, kind)
            .await
            .map_err(|e| upload_error(e.to_string()))?
    } else {
        client
            .upload(bytes, kind, UploadOptions::default())
            .await
            .map(Uploaded::from)
            .map_err(|e| upload_error(e.to_string()))?
    };
    Ok(uploaded)
}

fn upload_error(message: String) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        "UPLOAD_MEDIA_ERROR",
        message,
    )
}

/// A built media message and the newsletter media handle of its upload
/// (pass it to `deliver_media`).
pub(crate) struct MediaMessage {
    pub message: proto::Message,
    pub handle: Option<String>,
}

impl MediaMessage {
    fn new(uploaded: &Uploaded, message: proto::Message) -> Self {
        Self {
            message,
            handle: uploaded.handle.clone(),
        }
    }
}

fn boxed(ci: proto::ContextInfo) -> Option<Box<proto::ContextInfo>> {
    (ci != proto::ContextInfo::default()).then(|| Box::new(ci))
}

/// Decode, compress and thumbnail an image for sending.
pub(crate) async fn prepare_image(
    raw: Upload,
    compress: bool,
    hd: bool,
) -> ApiResult<media::image::PreparedImage> {
    tokio::task::spawn_blocking(move || media::image::prepare(raw.bytes, compress, hd))
        .await
        .map_err(ApiError::internal)?
        .map_err(|e| ApiError::internal(format!("failed to open image for sending: {e}")))
}

/// Upload a prepared image and build its message.
pub(crate) async fn image_message(
    client: &Client,
    recipient: &sdk::Jid,
    prepared: media::image::PreparedImage,
    caption: &str,
    ci: proto::ContextInfo,
) -> ApiResult<MediaMessage> {
    let (width, height, thumbnail, mime) = (
        prepared.width,
        prepared.height,
        prepared.thumbnail,
        prepared.mime,
    );
    let uploaded = upload(client, prepared.bytes, MediaType::Image, recipient).await?;
    let mut message = wa::media::image_message(&uploaded, {
        let mut o = ImageOptions::default();
        o.caption = Some(caption.to_owned());
        o.mimetype = Some(mime);
        o.jpeg_thumbnail = thumbnail.map(Into::into);
        o.context_info = boxed(ci);
        o
    });
    if let Some(img) = message.image_message.as_option_mut() {
        img.width = Some(width);
        img.height = Some(height);
    }
    Ok(MediaMessage::new(&uploaded, message))
}

/// Video build options.
pub(crate) struct VideoBuild<'a> {
    pub compress: bool,
    pub hd: bool,
    pub caption: &'a str,
    pub gif_playback: bool,
}

/// Thumbnail, transcode and upload a video and build its message.
pub(crate) async fn video_message(
    client: &Client,
    recipient: &sdk::Jid,
    raw: Upload,
    opts: VideoBuild<'_>,
    ci: proto::ContextInfo,
) -> ApiResult<MediaMessage> {
    if !ffmpeg::available() {
        return Err(ApiError::internal("ffmpeg not installed"));
    }
    let dir = tempfile::tempdir().map_err(ApiError::internal)?;
    let input = write_temp(dir.path(), &raw.filename, &raw.bytes).await?;
    let thumbnail = ffmpeg::video_thumbnail(&input)
        .await
        .map_err(|e| ApiError::internal(format!("failed to create thumbnail: {e}")))?;
    let bytes = match ffmpeg::transcode_video(&input, opts.compress, opts.hd).await {
        Ok(Some(out)) => out,
        Ok(None) => raw.bytes,
        Err(e) if opts.hd => {
            return Err(ApiError::internal(format!(
                "failed to convert video to HD: {e}"
            )));
        }
        Err(e) => {
            tracing::warn!(error = %e, "video compression failed, sending original");
            raw.bytes
        }
    };
    let seconds = ffmpeg::duration_secs(&input).await;
    let mime = media::detect_mime(&bytes, &raw.filename);
    let uploaded = upload(client, bytes, MediaType::Video, recipient).await?;
    let message = wa::media::video_message(&uploaded, {
        let mut o = VideoOptions::default();
        o.caption = Some(opts.caption.to_owned());
        o.mimetype = Some(mime);
        o.jpeg_thumbnail = Some(thumbnail.into());
        o.duration_seconds = (seconds > 0).then_some(seconds);
        o.gif_playback = Some(opts.gif_playback);
        o.context_info = boxed(ci);
        o
    });
    Ok(MediaMessage::new(&uploaded, message))
}

/// Upload audio (a voice note when `ptt`: OGG Opus with a waveform) and
/// build its message.
pub(crate) async fn audio_message(
    client: &Client,
    recipient: &sdk::Jid,
    raw: Upload,
    ptt: bool,
    ci: proto::ContextInfo,
) -> ApiResult<MediaMessage> {
    let mut mime = media::detect_mime(&raw.bytes, &raw.filename);
    let dir = tempfile::tempdir().map_err(ApiError::internal)?;
    let input = write_temp(dir.path(), &raw.filename, &raw.bytes).await?;
    let seconds = ffmpeg::duration_secs(&input).await;

    let mut bytes = raw.bytes;
    let mut waveform = None;
    if ptt {
        waveform = Some(ffmpeg::waveform(&input, seconds).await);
        if !mime.starts_with("audio/ogg") {
            if !ffmpeg::available() {
                return Err(ApiError::internal(
                    "ffmpeg not installed (required for PTT voice notes)",
                ));
            }
            bytes = ffmpeg::to_ogg_opus(&input).await.map_err(|e| {
                ApiError::internal(format!("failed to convert audio to OGG Opus for PTT: {e}"))
            })?;
        }
        mime = "audio/ogg; codecs=opus".to_owned();
    }
    let uploaded = upload(client, bytes, MediaType::Audio, recipient).await?;
    let message = wa::media::audio_message(&uploaded, {
        let mut o = AudioOptions::default();
        o.mimetype = Some(mime);
        o.duration_seconds = Some(seconds);
        o.ptt = Some(ptt);
        o.waveform = waveform.map(Into::into);
        o.context_info = boxed(ci);
        o
    });
    Ok(MediaMessage::new(&uploaded, message))
}

pub async fn send_image(
    device: &DeviceInstance,
    mut req: ImageRequest,
    file: Option<Upload>,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_source(
        file.as_ref(),
        req.image_url.as_deref(),
        "Image",
        "ImageURL",
        settings.strict_urls,
    )?;
    if let Some(f) = &file
        && !matches!(
            f.content_type.as_str(),
            "image/jpeg" | "image/jpg" | "image/png"
        )
    {
        return Err(ApiError::validation(
            "your image is not allowed. please use jpg/jpeg/png",
        ));
    }
    validate_duration(req.duration)?;
    validate_group_status(
        req.as_group_status,
        &req.phone,
        req.duration,
        req.reply_message_id.as_deref(),
        req.view_once,
        false,
    )?;
    validate_allow_reshare(req.allow_reshare, &req.phone, req.as_group_status)?;
    validate_mentions(&req.mentions)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    if req.as_group_status {
        require_group_status_permission(&client, &recipient).await?;
    }
    let raw = source(
        file,
        req.image_url.as_deref(),
        media::MAX_IMAGE_SIZE,
        "image",
    )
    .await?;
    let prepared = prepare_image(raw, req.compress, req.hd).await?;

    let mut ci = base_context(req.is_forwarded, req.duration);
    let mentions = resolve_mentions(
        &client,
        &req.caption,
        &req.mentions,
        &recipient,
        settings.lookup_recipient,
    )
    .await;
    if !mentions.is_empty() {
        ci.mentioned_jid = mentions;
    }
    merge_reply(device, &mut ci, req.reply_message_id.as_deref(), &recipient).await;

    let mut built = image_message(&client, &recipient, prepared, &req.caption, ci).await?;
    if let Some(img) = built.message.image_message.as_option_mut() {
        img.view_once = Some(req.view_once);
    }
    if req.as_group_status {
        built.message = wa::message::wrap_group_status(built.message);
    }

    let label = if req.caption.is_empty() {
        "🖼️ Image"
    } else {
        req.caption.as_str()
    };
    let message_id = deliver_media(
        device,
        &client,
        &recipient,
        built.message,
        label,
        built.handle.as_deref(),
    )
    .await?;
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

pub async fn send_file(
    device: &DeviceInstance,
    mut req: FileRequest,
    file: Option<Upload>,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_source(
        file.as_ref(),
        req.file_url.as_deref(),
        "File",
        "FileURL",
        settings.strict_urls,
    )?;
    if let Some(f) = &file
        && f.bytes.len() > media::MAX_FILE_SIZE
    {
        let max = human_bytes(media::MAX_FILE_SIZE);
        return Err(ApiError::validation(format!(
            "max file upload is {max}, please upload in cloud and send via text if your file is higher than {max}"
        )));
    }
    validate_duration(req.duration)?;
    validate_mentions(&req.mentions)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let raw = source(file, req.file_url.as_deref(), media::MAX_FILE_SIZE, "file").await?;
    let mime = media::document_mime(&raw.filename, &raw.bytes);
    let thumbnail = if mime.starts_with("image/") {
        media::image::thumbnail_of(&raw.bytes)
    } else {
        None
    };

    let mut ci = base_context(req.is_forwarded, req.duration);
    let mentions = resolve_mentions(
        &client,
        &req.caption,
        &req.mentions,
        &recipient,
        settings.lookup_recipient,
    )
    .await;
    if !mentions.is_empty() {
        ci.mentioned_jid = mentions;
    }
    merge_reply(device, &mut ci, req.reply_message_id.as_deref(), &recipient).await;

    let uploaded = upload(&client, raw.bytes, MediaType::Document, &recipient).await?;
    let message = wa::media::document_message(&uploaded, {
        let mut o = DocumentOptions::default();
        o.mimetype = Some(mime);
        o.file_name = Some(raw.filename.clone());
        o.title = Some(raw.filename.clone());
        o.caption = Some(req.caption.clone());
        o.jpeg_thumbnail = thumbnail.map(Into::into);
        o.context_info = boxed(ci);
        o
    });
    let label = if req.caption.is_empty() {
        format!("📄 {}", raw.filename)
    } else {
        req.caption.clone()
    };
    let message_id = deliver_media(
        device,
        &client,
        &recipient,
        message,
        &label,
        uploaded.handle.as_deref(),
    )
    .await?;
    Ok(SendResponse {
        status: format!(
            "Document sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

async fn write_temp(dir: &Path, name: &str, bytes: &[u8]) -> ApiResult<std::path::PathBuf> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    let path = dir.join(format!("input.{ext}"));
    tokio::fs::write(&path, bytes)
        .await
        .map_err(ApiError::internal)?;
    Ok(path)
}

pub async fn send_video(
    device: &DeviceInstance,
    mut req: VideoRequest,
    file: Option<Upload>,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_source(
        file.as_ref(),
        req.video_url.as_deref(),
        "Video",
        "VideoURL",
        settings.strict_urls,
    )?;
    if let Some(f) = &file {
        if !matches!(
            f.content_type.as_str(),
            "video/mp4" | "video/x-matroska" | "video/avi" | "video/x-msvideo"
        ) {
            return Err(ApiError::validation(
                "your video type is not allowed. please use mp4/mkv/avi/x-msvideo",
            ));
        }
        if f.bytes.len() > media::MAX_VIDEO_SIZE {
            let max = human_bytes(media::MAX_VIDEO_SIZE);
            return Err(ApiError::validation(format!(
                "max video upload is {max}, please upload in cloud and send via text if your file is higher than {max}"
            )));
        }
    }
    validate_duration(req.duration)?;
    validate_group_status(
        req.as_group_status,
        &req.phone,
        req.duration,
        req.reply_message_id.as_deref(),
        req.view_once,
        req.as_note,
    )?;
    validate_allow_reshare(req.allow_reshare, &req.phone, req.as_group_status)?;
    validate_mentions(&req.mentions)?;
    if req.as_note {
        if !req.caption.is_empty() {
            return Err(ApiError::validation(
                "caption: cannot be used with as_note.",
            ));
        }
        if req.view_once {
            return Err(ApiError::validation(
                "view_once: cannot be used with as_note.",
            ));
        }
        if req.gif_playback {
            return Err(ApiError::validation(
                "gif_playback: cannot be used with as_note.",
            ));
        }
        if req.phone.ends_with("@newsletter") || req.phone == "status@broadcast" {
            return Err(ApiError::validation(
                "as_note: not supported for channels or status updates.",
            ));
        }
    }

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    if req.as_group_status {
        require_group_status_permission(&client, &recipient).await?;
    }
    let raw = source(
        file,
        req.video_url.as_deref(),
        media::MAX_VIDEO_SIZE,
        "video",
    )
    .await?;
    let mut ci = base_context(req.is_forwarded, req.duration);
    let mentions = resolve_mentions(
        &client,
        &req.caption,
        &req.mentions,
        &recipient,
        settings.lookup_recipient,
    )
    .await;
    if !mentions.is_empty() {
        ci.mentioned_jid = mentions;
    }
    merge_reply(device, &mut ci, req.reply_message_id.as_deref(), &recipient).await;

    let mut built = video_message(
        &client,
        &recipient,
        raw,
        VideoBuild {
            compress: req.compress,
            hd: req.hd,
            caption: &req.caption,
            gif_playback: req.gif_playback,
        },
        ci,
    )
    .await?;
    if let Some(v) = built.message.video_message.as_option_mut() {
        v.view_once = Some(req.view_once);
    }
    if req.as_note
        && let Some(v) = built.message.video_message.take()
    {
        built.message.ptv_message = crate::wa::sdk::protobuf::MessageField::some(v);
    }
    if req.as_group_status {
        built.message = wa::message::wrap_group_status(built.message);
    }
    let label = if req.caption.is_empty() {
        "🎥 Video"
    } else {
        req.caption.as_str()
    };
    let message_id = deliver_media(
        device,
        &client,
        &recipient,
        built.message,
        label,
        built.handle.as_deref(),
    )
    .await?;
    Ok(SendResponse {
        status: format!(
            "Video sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

const AUDIO_MIMES: [&str; 16] = [
    "audio/aac",
    "audio/amr",
    "audio/flac",
    "audio/m4a",
    "audio/m4r",
    "audio/mp3",
    "audio/mpeg",
    "audio/ogg",
    "audio/vnd.wav",
    "audio/vnd.wave",
    "audio/wav",
    "audio/wave",
    "audio/wma",
    "audio/x-ms-wma",
    "audio/x-pn-wav",
    "audio/x-wav",
];

pub async fn send_audio(
    device: &DeviceInstance,
    mut req: AudioRequest,
    file: Option<Upload>,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &req.phone)])?;
    validate_phone_number(&req.phone)?;
    validate_source(
        file.as_ref(),
        req.audio_url.as_deref(),
        "Audio",
        "AudioURL",
        settings.strict_urls,
    )?;
    if let Some(f) = &file
        && !AUDIO_MIMES.contains(&f.content_type.as_str())
    {
        let list: String = AUDIO_MIMES.iter().map(|m| format!("{m},")).collect();
        return Err(ApiError::validation(format!(
            "your audio type is not allowed. please use ({list})"
        )));
    }
    validate_duration(req.duration)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let raw = source(
        file,
        req.audio_url.as_deref(),
        media::MAX_FILE_SIZE,
        "audio",
    )
    .await?;
    let mut ci = base_context(req.is_forwarded, req.duration);
    merge_reply(device, &mut ci, req.reply_message_id.as_deref(), &recipient).await;
    let built = audio_message(&client, &recipient, raw, req.ptt, ci).await?;
    let message_id = deliver_media(
        device,
        &client,
        &recipient,
        built.message,
        "🎵 Audio",
        built.handle.as_deref(),
    )
    .await?;
    Ok(SendResponse {
        status: format!(
            "Send audio success {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_validation_messages() {
        assert_eq!(
            validate_source(None, None, "Image", "ImageURL", true)
                .unwrap_err()
                .message,
            "either Image or ImageURL must be provided"
        );
        assert_eq!(
            validate_source(None, Some("nope"), "Image", "ImageURL", true)
                .unwrap_err()
                .message,
            "ImageURL must be a valid URL"
        );
        assert!(
            validate_source(None, Some("https://x.y/a.png"), "Image", "ImageURL", true).is_ok()
        );
        assert!(validate_source(Some(&Upload::default()), None, "Image", "ImageURL", true).is_ok());
        assert!(is_http_url("http://x.y/a.png"));
        assert!(is_http_url("HTTPS://u@x.y/"));
        assert!(!is_http_url("http://u@x.y/"));
        assert!(!is_http_url("http://@x.y/"));
        assert!(is_http_url("http://x.y/a@b.png?c=d@e"));
        assert!(!is_http_url("ftp://x.y/a.png"));
        // GOWA v10.5.0: credentials only over HTTPS; WAHA mode is lenient.
        let creds = Some("http://u:p@x.y/a.png");
        assert!(validate_source(None, creds, "Image", "ImageURL", true).is_err());
        assert!(validate_source(None, creds, "Image", "ImageURL", false).is_ok());
        assert!(
            validate_source(
                None,
                Some("https://u:p@x.y/a.png"),
                "Image",
                "ImageURL",
                true
            )
            .is_ok()
        );
    }

    #[test]
    fn image_compress_defaults_true() {
        let r: ImageRequest = serde_json::from_str(r#"{"phone":"1"}"#).unwrap();
        assert!(r.compress);
        let r: ImageRequest = serde_json::from_str(r#"{"phone":"1","compress":false}"#).unwrap();
        assert!(!r.compress);
    }

    #[test]
    fn sizes_render_like_humanize() {
        assert_eq!(human_bytes(media::MAX_FILE_SIZE), "50 MB");
        assert_eq!(human_bytes(media::MAX_VIDEO_SIZE), "100 MB");
    }
}

#[cfg(test)]
mod form_tests {
    use super::*;

    #[test]
    fn form_binding_with_flattened_base() {
        let r: VideoRequest = serde_html_form::from_str(
            "phone=628&duration=86400&is_forwarded=true&mentions=1&mentions=2&gif_playback=true",
        )
        .unwrap();
        assert_eq!(r.duration, Some(86400));
        assert!(r.is_forwarded);
        assert!(r.gif_playback);
        assert_eq!(r.mentions, vec!["1", "2"]);
    }
}
