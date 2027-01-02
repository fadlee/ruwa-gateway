//! Uploaded media and the message builders that consume it.
//!
//! The SDK's [`UploadResponse`] always carries encryption fields, and its
//! builders (`sdk::media::*_message`) always write them. Newsletter media is
//! uploaded unencrypted (whatsmeow `UploadNewsletter`): no `media_key`,
//! `file_enc_sha256` or `media_key_timestamp`, plus a media `handle` that the
//! send stanza must carry. [`Uploaded`] covers both kinds, and the builders
//! here mirror the SDK's but leave the encryption fields out when absent.

use super::{
    proto,
    sdk::{
        media::{AudioOptions, DocumentOptions, ImageOptions, VideoOptions},
        protobuf::MessageField,
        upload::UploadResponse,
    },
};

/// Encryption fields of an E2E upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encryption {
    pub media_key: Vec<u8>,
    pub file_enc_sha256: Vec<u8>,
    pub media_key_timestamp: i64,
}

/// A media upload, encrypted (chats, groups, status) or plaintext
/// (newsletters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub url: String,
    pub direct_path: String,
    pub file_sha256: Vec<u8>,
    pub file_length: u64,
    pub encryption: Option<Encryption>,
    pub streaming_sidecar: Option<Vec<u8>>,
    /// Newsletter media handle, sent as the stanza's `media_id`.
    pub handle: Option<String>,
}

impl From<UploadResponse> for Uploaded {
    fn from(u: UploadResponse) -> Self {
        Self {
            url: u.url,
            direct_path: u.direct_path,
            file_sha256: u.file_sha256.as_bytes().to_vec(),
            file_length: u.file_length,
            encryption: Some(Encryption {
                media_key: u.media_key.as_bytes().to_vec(),
                file_enc_sha256: u.file_enc_sha256.as_bytes().to_vec(),
                media_key_timestamp: u.media_key_timestamp,
            }),
            streaming_sidecar: u.streaming_sidecar.map(|s| s.into_vec()),
            handle: None,
        }
    }
}

/// Writes the CDN fields every media proto shares.
macro_rules! cdn_fields {
    ($m:expr, $u:expr) => {{
        let u: &Uploaded = $u;
        $m.url = Some(u.url.clone());
        $m.direct_path = Some(u.direct_path.clone());
        $m.file_sha256 = Some(u.file_sha256.clone());
        $m.file_length = Some(u.file_length);
        if let Some(e) = &u.encryption {
            $m.media_key = Some(e.media_key.clone());
            $m.file_enc_sha256 = Some(e.file_enc_sha256.clone());
            $m.media_key_timestamp = Some(e.media_key_timestamp);
        }
    }};
}

fn context(ci: Option<Box<proto::ContextInfo>>) -> MessageField<proto::ContextInfo> {
    ci.map(|ci| MessageField::some(*ci)).unwrap_or_default()
}

/// `sdk::media::image_message` for any [`Uploaded`].
pub fn image_message(u: &Uploaded, opts: ImageOptions) -> proto::Message {
    let mut m = proto::message::ImageMessage::default();
    cdn_fields!(m, u);
    m.mimetype = Some(opts.mimetype.unwrap_or_else(|| "image/jpeg".into()));
    m.caption = opts.caption;
    m.jpeg_thumbnail = opts.jpeg_thumbnail.map(|t| t.into_vec());
    m.context_info = context(opts.context_info);
    let mut msg = proto::Message::default();
    msg.image_message = MessageField::some(m);
    msg
}

/// `sdk::media::video_message` for any [`Uploaded`].
pub fn video_message(u: &Uploaded, opts: VideoOptions) -> proto::Message {
    let mut m = proto::message::VideoMessage::default();
    cdn_fields!(m, u);
    m.streaming_sidecar = u.streaming_sidecar.clone();
    m.mimetype = Some(opts.mimetype.unwrap_or_else(|| "video/mp4".into()));
    m.caption = opts.caption;
    m.jpeg_thumbnail = opts.jpeg_thumbnail.map(|t| t.into_vec());
    m.seconds = opts.duration_seconds;
    m.gif_playback = opts.gif_playback;
    m.context_info = context(opts.context_info);
    let mut msg = proto::Message::default();
    msg.video_message = MessageField::some(m);
    msg
}

/// `sdk::media::document_message` for any [`Uploaded`].
pub fn document_message(u: &Uploaded, opts: DocumentOptions) -> proto::Message {
    let mut m = proto::message::DocumentMessage::default();
    cdn_fields!(m, u);
    m.mimetype = Some(
        opts.mimetype
            .unwrap_or_else(|| "application/octet-stream".into()),
    );
    m.file_name = opts.file_name;
    m.title = opts.title;
    m.caption = opts.caption;
    m.page_count = opts.page_count;
    m.jpeg_thumbnail = opts.jpeg_thumbnail.map(|t| t.into_vec());
    m.context_info = context(opts.context_info);
    let mut msg = proto::Message::default();
    msg.document_message = MessageField::some(m);
    msg
}

/// `sdk::media::audio_message` for any [`Uploaded`].
pub fn audio_message(u: &Uploaded, opts: AudioOptions) -> proto::Message {
    let mut m = proto::message::AudioMessage::default();
    cdn_fields!(m, u);
    m.streaming_sidecar = u.streaming_sidecar.clone();
    m.mimetype = Some(
        opts.mimetype
            .unwrap_or_else(|| "audio/ogg; codecs=opus".into()),
    );
    m.seconds = opts.duration_seconds;
    m.ptt = opts.ptt;
    m.waveform = opts.waveform.map(|w| w.into_vec());
    m.context_info = context(opts.context_info);
    let mut msg = proto::Message::default();
    msg.audio_message = MessageField::some(m);
    msg
}

/// A WebP sticker from any [`Uploaded`].
pub fn sticker_message(u: &Uploaded) -> proto::message::StickerMessage {
    let mut m = proto::message::StickerMessage::default();
    cdn_fields!(m, u);
    m.mimetype = Some("image/webp".into());
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Uploaded {
        Uploaded {
            url: "https://mmg.whatsapp.net/n/1".into(),
            direct_path: "/n/1".into(),
            file_sha256: vec![3; 32],
            file_length: 10,
            encryption: None,
            streaming_sidecar: None,
            handle: Some("h".into()),
        }
    }

    fn encrypted() -> Uploaded {
        Uploaded {
            encryption: Some(Encryption {
                media_key: vec![1; 32],
                file_enc_sha256: vec![2; 32],
                media_key_timestamp: 1_700_000_000,
            }),
            streaming_sidecar: Some(vec![9]),
            handle: None,
            ..plain()
        }
    }

    #[test]
    fn plaintext_upload_has_no_encryption_fields() {
        let mut o = ImageOptions::default();
        o.caption = Some("c".into());
        let m = image_message(&plain(), o).image_message.unwrap();
        assert_eq!(m.url.as_deref(), Some("https://mmg.whatsapp.net/n/1"));
        assert_eq!(m.direct_path.as_deref(), Some("/n/1"));
        assert_eq!(m.file_sha256.as_deref(), Some(&[3u8; 32][..]));
        assert_eq!(m.file_length, Some(10));
        assert_eq!(m.media_key, None);
        assert_eq!(m.file_enc_sha256, None);
        assert_eq!(m.media_key_timestamp, None);
        assert_eq!(m.caption.as_deref(), Some("c"));
        assert_eq!(m.mimetype.as_deref(), Some("image/jpeg"));
    }

    #[test]
    fn encrypted_upload_matches_the_sdk_builders() {
        let u = encrypted();
        let a = audio_message(&u, AudioOptions::default())
            .audio_message
            .unwrap();
        assert_eq!(a.media_key.as_deref(), Some(&[1u8; 32][..]));
        assert_eq!(a.file_enc_sha256.as_deref(), Some(&[2u8; 32][..]));
        assert_eq!(a.media_key_timestamp, Some(1_700_000_000));
        assert_eq!(a.streaming_sidecar.as_deref(), Some(&[9u8][..]));
        assert_eq!(a.mimetype.as_deref(), Some("audio/ogg; codecs=opus"));
        let v = video_message(&u, VideoOptions::default())
            .video_message
            .unwrap();
        assert_eq!(v.mimetype.as_deref(), Some("video/mp4"));
        let d = document_message(&u, DocumentOptions::default())
            .document_message
            .unwrap();
        assert_eq!(d.mimetype.as_deref(), Some("application/octet-stream"));
        let s = sticker_message(&u);
        assert_eq!(s.media_key.as_deref(), Some(&[1u8; 32][..]));
        assert_eq!(s.mimetype.as_deref(), Some("image/webp"));
    }
}
