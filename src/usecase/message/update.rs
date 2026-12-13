//! Message edit (`POST /message/{id}/update`).

use std::collections::BTreeMap;

use super::{GenericResponse, UpdateRequest, own_jid, ozzo, stored, target};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::send::{self, is_url, link_preview_message, server_time},
    wa::{
        jid, message as msgx, proto,
        sdk::{protobuf::MessageField, send::EditOptions},
    },
};

/// GOWA `containsLinkToken`: `link` appears in `text` as a whole URL.
pub fn contains_link_token(text: &str, link: &str) -> bool {
    if link.is_empty() {
        return false;
    }
    const OPENERS: &[char] = &['(', '[', '{', '<', '"', '\'', '“', '‘'];
    const CLOSERS: &[char] = &[
        '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'', '”', '’',
    ];
    let starts_ok = |start: usize| {
        let prefix = &text[..start];
        let Some(last) = prefix.chars().next_back() else {
            return true;
        };
        if last.is_whitespace() {
            return true;
        }
        let before = prefix.trim_end_matches(OPENERS);
        if before.len() == prefix.len() {
            return false;
        }
        match before.chars().next_back() {
            None => true,
            Some(c) if c.is_whitespace() => true,
            Some(_) => !before
                .split_whitespace()
                .next_back()
                .is_some_and(|w| w.contains("://")),
        }
    };
    let ends_ok = |end: usize| {
        let rest = text[end..].trim_start_matches(CLOSERS);
        rest.chars().next().is_none_or(char::is_whitespace)
    };
    text.match_indices(link)
        .any(|(start, _)| starts_ok(start) && ends_ok(start + link.len()))
}

/// GOWA `UpdateMessage`: edit text (optionally with a link preview) or the
/// caption of an image/document, then mirror it into storage.
pub async fn update(
    device: &DeviceInstance,
    message_id: &str,
    mut req: UpdateRequest,
    account_validation: bool,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    let mut errors: BTreeMap<&str, &str> = [
        ("message", req.message.as_str()),
        ("message_id", message_id),
        ("phone", req.phone.as_str()),
    ]
    .into_iter()
    .filter(|(_, v)| v.trim().is_empty())
    .map(|(k, _)| (k, "cannot be blank"))
    .collect();
    if !req.link.is_empty() && !is_url(&req.link) {
        errors.insert("link", "must be a valid URL");
    }
    if !req.media_type.is_empty() && !matches!(req.media_type.as_str(), "image" | "document") {
        errors.insert("media_type", "must be a valid value");
    }
    ozzo(errors)?;
    if !req.media_type.is_empty() && !req.link.trim().is_empty() {
        return Err(ApiError::validation(
            "link: cannot be combined with media_type.",
        ));
    }

    let (client, chat) = target(device, &req.phone, account_validation).await?;
    // A caption edit only applies to a message of that type; with no stored
    // copy the type cannot be checked, so storage is left alone.
    let mut uncached_caption_edit = false;
    if !req.media_type.is_empty() {
        let message = stored(device, &chat, message_id).await.map_err(|e| {
            ApiError::internal(format!(
                "failed to resolve message {message_id}: {}",
                e.message
            ))
        })?;
        uncached_caption_edit = message.is_none();
        if let Some(m) = message.filter(|m| m.media_type != req.media_type) {
            let kind = if m.media_type.is_empty() {
                "text"
            } else {
                m.media_type.as_str()
            };
            return Err(ApiError::validation(format!(
                "media_type: message {message_id} is {kind}, not {}.",
                req.media_type
            )));
        }
    }

    let mut text = req.message.clone();
    let mut content = proto::Message::default();
    match req.media_type.as_str() {
        "image" => {
            let mut img = proto::message::ImageMessage::default();
            img.caption = Some(text.clone());
            content.image_message = MessageField::some(img);
        }
        "document" => {
            let mut doc = proto::message::DocumentMessage::default();
            doc.caption = Some(text.clone());
            content.document_message = MessageField::some(doc);
        }
        _ => content = msgx::conversation(text.clone()),
    }
    let link = req.link.trim();
    if !link.is_empty() {
        if !contains_link_token(&text, link) {
            text = if text.trim().is_empty() {
                link.to_owned()
            } else {
                format!("{}\n{link}", text.trim())
            };
        }
        content = link_preview_message(&text, link).await?;
    }

    let sent = client
        .edit_message_raw(chat.clone(), message_id, content, EditOptions::default())
        .await
        .map_err(send::send_error)?;
    let edit_id = sent.message_id.to_string();
    if !uncached_caption_edit {
        let own = own_jid(&client)
            .map(|j| j.to_string())
            .or_else(|| device.jid())
            .unwrap_or_default();
        crate::device::store_own_edit(
            device.chats(),
            &device.storage_partition(),
            &own,
            &chat,
            message_id,
            &edit_id,
            &text,
            crate::device::now(),
        )
        .await
        .map_err(|e| {
            ApiError::internal(format!(
                "WhatsApp action succeeded, but failed to update local message {message_id}: {e}"
            ))
        })?;
    }
    Ok(GenericResponse {
        message_id: edit_id,
        status: format!(
            "Update message success {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
    })
}
