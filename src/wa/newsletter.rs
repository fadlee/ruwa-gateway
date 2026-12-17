//! Newsletter (channel) media: plaintext upload and the `media_id` send.
//!
//! whatsapp-rust has no `UploadNewsletter` and its newsletter send cannot set
//! `media_id`, so both follow whatsmeow here (`upload.go` `rawUpload` with
//! `newsletter = true`, `send.go` `sendNewsletter`) on top of public SDK
//! pieces: the media connection, the client's HTTP client (which honours the
//! device proxy) and `send_node`.

use base64::{Engine, engine::general_purpose::URL_SAFE};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{
    Jid,
    media::Uploaded,
    proto,
    sdk::{
        MessageId, NodeBuilder,
        download::MediaType,
        http::HttpRequest,
        prelude::Client,
        wacore::{net::WHATSAPP_WEB_ORIGIN, send as wsend},
        waproto::codec::message_to_vec,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum NewsletterError {
    #[error("media type {0:?} cannot be sent to a newsletter")]
    UnsupportedMedia(MediaType),
    #[error("failed to refresh media connections: {0}")]
    MediaConn(String),
    #[error("no media hosts")]
    NoHosts,
    #[error("failed to execute request: {0}")]
    Http(String),
    #[error("upload failed with status code {0}")]
    Status(u16),
    #[error("failed to parse upload response: {0}")]
    Response(#[from] serde_json::Error),
    #[error("failed to send message: {0}")]
    Send(String),
}

#[derive(Deserialize)]
struct RawResponse {
    url: String,
    direct_path: String,
    #[serde(default)]
    handle: String,
}

/// whatsmeow `mmsType` for newsletter uploads: `newsletter-<type>`.
pub fn upload_path(kind: MediaType) -> Result<String, NewsletterError> {
    let mms = match kind {
        MediaType::Image | MediaType::Sticker => "image",
        MediaType::Video | MediaType::Gif => "video",
        MediaType::Audio | MediaType::Ptt => "audio",
        MediaType::Document => "document",
        MediaType::LinkThumbnail => "thumbnail-link",
        other => return Err(NewsletterError::UnsupportedMedia(other)),
    };
    Ok(format!("/newsletter/newsletter-{mms}"))
}

/// Upload URL: the token is the padded URL-safe base64 of the plaintext
/// SHA-256 (whatsmeow `base64.URLEncoding`), percent-encoded in the query.
pub fn upload_url(host: &str, path: &str, auth: &str, file_sha256: &[u8]) -> String {
    let token = URL_SAFE.encode(file_sha256);
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("auth", auth)
        .append_pair("token", &token)
        .finish();
    format!("https://{host}{path}/{token}?{query}")
}

/// whatsmeow `UploadNewsletter`: uploads `data` unencrypted.
pub async fn upload(
    client: &Client,
    data: Vec<u8>,
    kind: MediaType,
) -> Result<Uploaded, NewsletterError> {
    let path = upload_path(kind)?;
    let file_sha256 = Sha256::digest(&data).to_vec();
    let file_length = data.len() as u64;
    let body = bytes::Bytes::from(data);

    let mut force = false;
    let mut last = NewsletterError::NoHosts;
    // One retry with fresh auth after a 401/403, like the SDK's upload.
    for _ in 0..2 {
        let conn = client
            .refresh_media_conn(force)
            .await
            .map_err(|e| NewsletterError::MediaConn(e.to_string()))?;
        if conn.hosts.is_empty() {
            return Err(NewsletterError::NoHosts);
        }
        let mut retry_auth = false;
        for host in &conn.hosts {
            let request =
                HttpRequest::post(upload_url(&host.hostname, &path, &conn.auth, &file_sha256))
                    .with_header("Content-Type", "application/octet-stream")
                    .with_header("Origin", WHATSAPP_WEB_ORIGIN)
                    .with_header("Referer", format!("{WHATSAPP_WEB_ORIGIN}/"))
                    .with_body(body.clone());
            let response = match client.http_client().execute(request).await {
                Ok(r) => r,
                Err(e) => {
                    last = NewsletterError::Http(e.to_string());
                    continue;
                }
            };
            match response.status_code {
                200..=299 => {
                    let raw: RawResponse = serde_json::from_slice(&response.body)?;
                    return Ok(Uploaded {
                        url: raw.url,
                        direct_path: raw.direct_path,
                        file_sha256,
                        file_length,
                        encryption: None,
                        streaming_sidecar: None,
                        handle: Some(raw.handle).filter(|h| !h.is_empty()),
                    });
                }
                401 | 403 if !force => {
                    retry_auth = true;
                    last = NewsletterError::Status(response.status_code);
                    break;
                }
                status => last = NewsletterError::Status(status),
            }
        }
        if !retry_auth {
            break;
        }
        force = true;
    }
    Err(last)
}

/// The `<message>` stanza whatsmeow `sendNewsletter` builds, with the media
/// handle as `media_id`.
pub fn stanza(
    to: &Jid,
    id: &str,
    message: &proto::Message,
    media_id: Option<&str>,
) -> super::sdk::wacore_binary::Node {
    let mut plaintext = NodeBuilder::new("plaintext");
    if let Some(mt) = wsend::media_type_from_message(message) {
        plaintext = plaintext.attr("mediatype", mt);
    }
    let mut children = vec![plaintext.bytes(message_to_vec(message)).build()];
    children.extend(wsend::message_meta_from_message(message));
    let mut node = NodeBuilder::new("message")
        .attr("to", to.clone())
        .attr("type", wsend::stanza_type_from_message(message))
        .attr("id", id);
    if let Some(media_id) = media_id.filter(|m| !m.is_empty()) {
        node = node.attr("media_id", media_id);
    }
    node.children(children).build()
}

/// Sends a newsletter message carrying a media handle; returns its id.
pub async fn send(
    client: &Client,
    to: &Jid,
    message: &proto::Message,
    media_id: &str,
    id: Option<MessageId>,
) -> Result<String, NewsletterError> {
    let id = id.unwrap_or_else(|| client.generate_message_id());
    client
        .send_node(stanza(to, id.as_str(), message, Some(media_id)))
        .await
        .map_err(|e| NewsletterError::Send(e.to_string()))?;
    Ok(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_paths_follow_whatsmeow() {
        assert_eq!(
            upload_path(MediaType::Image).unwrap(),
            "/newsletter/newsletter-image"
        );
        assert_eq!(
            upload_path(MediaType::Sticker).unwrap(),
            "/newsletter/newsletter-image"
        );
        assert_eq!(
            upload_path(MediaType::Video).unwrap(),
            "/newsletter/newsletter-video"
        );
        assert_eq!(
            upload_path(MediaType::Audio).unwrap(),
            "/newsletter/newsletter-audio"
        );
        assert_eq!(
            upload_path(MediaType::Document).unwrap(),
            "/newsletter/newsletter-document"
        );
        assert!(upload_path(MediaType::History).is_err());
    }

    #[test]
    fn upload_url_encodes_token_and_auth() {
        let url = upload_url(
            "mmg.whatsapp.net",
            "/newsletter/newsletter-image",
            "a+b/c=",
            &[0xfb; 32],
        );
        let token = URL_SAFE.encode([0xfb; 32]);
        assert!(token.ends_with('='), "padded like Go's URLEncoding");
        assert_eq!(
            url,
            format!(
                "https://mmg.whatsapp.net/newsletter/newsletter-image/{token}?auth=a%2Bb%2Fc%3D&token={}",
                token.replace('=', "%3D")
            )
        );
    }

    #[test]
    fn stanza_carries_media_id_and_mediatype() {
        let to: Jid = "120363000000000001@newsletter".parse().unwrap();
        let mut img = proto::message::ImageMessage::default();
        img.mimetype = Some("image/jpeg".into());
        let mut msg = proto::Message::default();
        msg.image_message = super::super::sdk::protobuf::MessageField::some(img);

        let node = stanza(&to, "ABC", &msg, Some("handle-1"));
        assert_eq!(node.tag, "message");
        let mut attrs = node.attrs();
        assert_eq!(
            attrs.optional_string("to").as_deref(),
            Some("120363000000000001@newsletter")
        );
        assert_eq!(attrs.optional_string("id").as_deref(), Some("ABC"));
        assert_eq!(attrs.optional_string("type").as_deref(), Some("media"));
        assert_eq!(
            attrs.optional_string("media_id").as_deref(),
            Some("handle-1")
        );
        let plaintext = node
            .get_optional_child("plaintext")
            .expect("plaintext child");
        assert_eq!(
            plaintext.attrs().optional_string("mediatype").as_deref(),
            Some("image")
        );

        let without = stanza(&to, "ABC", &msg, None);
        assert!(without.attrs().optional_string("media_id").is_none());
    }
}
