//! Structured sends: contact, location, and link preview.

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
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct LinkRequest {
    pub phone: String,
    pub duration: Option<i64>,
    pub is_forwarded: bool,
    pub caption: String,
    pub link: String,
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
    let ci = base_context(req.is_forwarded, req.duration);
    if ci != proto::ContextInfo::default() {
        location.context_info = sdk::protobuf::MessageField::some(ci);
    }
    let mut message = proto::Message::default();
    message.location_message = sdk::protobuf::MessageField::some(location);

    let label = format!("📍 {}, {}", req.latitude, req.longitude);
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
    let mut ext = proto::message::ExtendedTextMessage::default();
    ext.text = Some(text.to_owned());
    ext.title = Some(preview.title);
    ext.matched_text = Some(link.to_owned());
    ext.description = Some(preview.description);
    ext.preview_type = Some(proto::message::extended_text_message::PreviewType::None);
    ext.jpeg_thumbnail = thumbnail;
    let mut message = proto::Message::default();
    message.extended_text_message = sdk::protobuf::MessageField::some(ext);
    Ok(message)
}

pub async fn send_link(
    device: &DeviceInstance,
    mut req: LinkRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    required(&[
        ("caption", &req.caption),
        ("link", &req.link),
        ("phone", &req.phone),
    ])?;
    if !is_http_url(req.link.trim()) {
        return Err(ApiError::validation("link: must be a valid URL."));
    }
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
    let mut message = link_preview_message(&text, &link).await?;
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
    fn coordinates() {
        assert_eq!(parse_coordinate("-6.2", 90.0, "latitude").unwrap(), -6.2);
        assert!(parse_coordinate("91", 90.0, "latitude").is_err());
        assert!(parse_coordinate("abc", 180.0, "longitude").is_err());
    }
}
