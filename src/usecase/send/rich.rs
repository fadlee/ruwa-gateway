//! Structured sends: contact, location, and link preview.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    SendResponse, base_context, deliver,
    media::{SendSettings, is_http_url, prologue},
    required, server_time, validate_duration, validate_phone_number,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    media::fetch,
    usecase::chat::ozzo,
    wa::{jid, proto, sdk},
};

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ContactRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub contact_name: String,
    pub contact_phone: String,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct LocationRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub latitude: String,
    pub longitude: String,
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct LinkRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub caption: String,
    pub link: String,
    /// GOWA v10.6.0 custom preview: any nonempty field replaces the
    /// metadata fetched from `link`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preview_title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preview_description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preview_thumbnail_url: String,
}

impl LinkRequest {
    fn is_custom_preview(&self) -> bool {
        !(self.preview_title.is_empty()
            && self.preview_description.is_empty()
            && self.preview_thumbnail_url.is_empty())
    }
}

pub async fn send_contact(
    device: &DeviceInstance,
    mut req: ContactRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[
        ("phone", &req.phone),
        ("contact_phone", &req.contact_phone),
        ("contact_name", &req.contact_name),
    ])?;
    validate_phone_number(&req.phone)?;
    validate_phone_number(&req.contact_phone)
        .map_err(|e| ApiError::validation(format!("contact {}", e.message)))?;
    validate_duration(req.duration)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let name = req.contact_name.trim().to_owned();
    let phone = req.contact_phone.replace('+', "").trim().to_owned();
    let vcard = format!(
        "BEGIN:VCARD\nVERSION:3.0\nN:;{name};;;\nFN:{name}\nTEL;type=CELL;waid={phone}:+{phone}\nEND:VCARD"
    );

    let mut contact = proto::message::ContactMessage::default();
    contact.display_name = Some(name.clone());
    contact.vcard = Some(vcard);
    let ci = base_context(req.is_forwarded, req.duration);
    if ci != proto::ContextInfo::default() {
        contact.context_info = sdk::protobuf::MessageField::some(ci);
    }
    let mut message = proto::Message::default();
    message.contact_message = sdk::protobuf::MessageField::some(contact);

    let label = if phone.is_empty() {
        format!("👤 {name}")
    } else {
        format!("👤 {name} (+{phone})")
    };
    let message_id = deliver(device, &client, &recipient, message, &label).await?;
    Ok(SendResponse {
        status: format!(
            "Contact sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

fn parse_coordinate(value: &str, limit: f64, field: &str) -> ApiResult<f64> {
    match value.trim().parse::<f64>() {
        Ok(v) if v.abs() <= limit => Ok(v),
        _ => Err(ApiError::validation(format!(
            "{field}: must be a valid {field}."
        ))),
    }
}

pub async fn send_location(
    device: &DeviceInstance,
    mut req: LocationRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[
        ("phone", &req.phone),
        ("latitude", &req.latitude),
        ("longitude", &req.longitude),
    ])?;
    let lat = parse_coordinate(&req.latitude, 90.0, "latitude")?;
    let lng = parse_coordinate(&req.longitude, 180.0, "longitude")?;
    validate_phone_number(&req.phone)?;
    validate_duration(req.duration)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let mut location = proto::message::LocationMessage::default();
    location.degrees_latitude = Some(lat);
    location.degrees_longitude = Some(lng);
    let name = req.name.trim();
    if !name.is_empty() {
        location.name = Some(name.to_owned());
    }
    let address = req.address.trim();
    if !address.is_empty() {
        location.address = Some(address.to_owned());
    }
    let ci = base_context(req.is_forwarded, req.duration);
    if ci != proto::ContextInfo::default() {
        location.context_info = sdk::protobuf::MessageField::some(ci);
    }
    let mut message = proto::Message::default();
    message.location_message = sdk::protobuf::MessageField::some(location);

    let label = if !name.is_empty() {
        format!("📍 {name}")
    } else {
        format!("📍 {}, {}", req.latitude, req.longitude)
    };
    let message_id = deliver(device, &client, &recipient, message, &label).await?;
    Ok(SendResponse {
        status: format!(
            "Send location success {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

/// GOWA `buildLinkPreviewMessage` (inline JPEG thumbnail only).
pub(crate) async fn link_preview_message(text: &str, link: &str) -> ApiResult<proto::Message> {
    let (preview, thumbnail) = fetch::link_preview(link)
        .await
        .map_err(|e| ApiError::internal(format!("failed to fetch link preview: {e}")))?;
    Ok(preview_message(text, link, preview, thumbnail))
}

/// GOWA `buildLinkPreviewMessage` with a custom preview: the linked page is
/// never fetched; only the thumbnail URL is.
async fn custom_preview_message(text: &str, req: &LinkRequest) -> ApiResult<proto::Message> {
    let thumbnail = if req.preview_thumbnail_url.is_empty() {
        None
    } else {
        let bytes = fetch::preview_image(&req.preview_thumbnail_url)
            .await
            .map_err(|_| ApiError::validation("could not download preview thumbnail"))?;
        Some(
            crate::media::image::thumbnail_of(&bytes)
                .ok_or_else(|| ApiError::validation("invalid preview thumbnail"))?,
        )
    };
    let preview = fetch::LinkPreview {
        title: req.preview_title.clone(),
        description: req.preview_description.clone(),
        image_url: None,
    };
    Ok(preview_message(text, req.link.trim(), preview, thumbnail))
}

fn preview_message(
    text: &str,
    link: &str,
    preview: fetch::LinkPreview,
    thumbnail: Option<Vec<u8>>,
) -> proto::Message {
    let mut ext = proto::message::ExtendedTextMessage::default();
    ext.text = Some(text.to_owned());
    ext.title = Some(preview.title);
    ext.matched_text = Some(link.to_owned());
    ext.description = Some(preview.description);
    ext.preview_type = Some(proto::message::extended_text_message::PreviewType::None);
    ext.jpeg_thumbnail = thumbnail;
    let mut message = proto::Message::default();
    message.extended_text_message = sdk::protobuf::MessageField::some(ext);
    message
}

/// GOWA `ValidateSendLink` (ozzo, every field at once).
fn validate_link(req: &LinkRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    for (field, value) in [
        ("caption", &req.caption),
        ("link", &req.link),
        ("phone", &req.phone),
    ] {
        if value.trim().is_empty() {
            errors.insert(field, "cannot be blank".to_owned());
        }
    }
    if !errors.contains_key("link") && !is_http_url(req.link.trim()) {
        errors.insert("link", "must be a valid URL".to_owned());
    }
    for (field, value, max) in [
        ("preview_title", &req.preview_title, 512),
        ("preview_description", &req.preview_description, 2048),
    ] {
        if value.chars().count() > max {
            errors.insert(field, format!("the length must be no more than {max}"));
        }
    }
    if !req.preview_thumbnail_url.is_empty() && !is_http_url(&req.preview_thumbnail_url) {
        errors.insert("preview_thumbnail_url", "must be a valid URL".to_owned());
    }
    ozzo(errors)
}

pub async fn send_link(
    device: &DeviceInstance,
    mut req: LinkRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    validate_link(&req)?;
    validate_phone_number(&req.phone)?;
    validate_duration(req.duration)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let link = req.link.trim().to_owned();
    let caption = req.caption.trim();
    let text = if caption.is_empty() {
        link.clone()
    } else {
        format!("{caption}\n{link}")
    };
    let mut message = if req.is_custom_preview() {
        custom_preview_message(&text, &req).await?
    } else {
        link_preview_message(&text, &link).await?
    };
    let ci = base_context(req.is_forwarded, req.duration);
    if ci != proto::ContextInfo::default()
        && let Some(ext) = message.extended_text_message.as_option_mut()
    {
        ext.context_info = sdk::protobuf::MessageField::some(ci);
    }

    let message_id = deliver(device, &client, &recipient, message, &text).await?;
    Ok(SendResponse {
        status: format!(
            "Link sent to {} (server timestamp: {})",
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
    fn link_validation_matches_gowa() {
        let base = || LinkRequest {
            phone: "628123".into(),
            caption: "c".into(),
            link: "https://example.com".into(),
            ..Default::default()
        };
        assert!(validate_link(&base()).is_ok());
        let mut req = base();
        req.link = "ftp://example.com".into();
        req.preview_title = "x".repeat(513);
        req.preview_thumbnail_url = "javascript:alert(1)".into();
        assert_eq!(
            validate_link(&req).unwrap_err().message,
            "link: must be a valid URL; preview_thumbnail_url: must be a valid URL; \
             preview_title: the length must be no more than 512."
        );
        let mut req = base();
        req.preview_description = "é".repeat(2048);
        assert!(validate_link(&req).is_ok());
        assert!(req.is_custom_preview());
        assert!(!base().is_custom_preview());
    }

    #[test]
    fn coordinates() {
        assert_eq!(parse_coordinate("-6.2", 90.0, "latitude").unwrap(), -6.2);
        assert!(parse_coordinate("91", 90.0, "latitude").is_err());
        assert!(parse_coordinate("abc", 180.0, "longitude").is_err());
    }
}
