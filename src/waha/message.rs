//! WAHA `WAMessage` from an incoming (or API-sent) message, following the
//! GOWS engine (`toWAMessage`, `extractBody`, `extractReplyTo`,
//! `extractWALocation`, `extractVCards`) and WAHA `MediaManager`.

use std::path::Path;

use base64::Engine;
use serde_json::{Map, Value, json};

use super::ids;
use crate::{
    events::IncomingMessage,
    wa::{message as msgx, proto, sdk::prelude::Client},
};

/// `WAMessageAck`.
pub const ACK_ERROR: i64 = -1;
pub const ACK_PENDING: i64 = 0;
pub const ACK_SERVER: i64 = 1;
pub const ACK_DEVICE: i64 = 2;
pub const ACK_READ: i64 = 3;
pub const ACK_PLAYED: i64 = 4;

pub fn ack_name(ack: i64) -> &'static str {
    match ack {
        ACK_ERROR => "ERROR",
        ACK_PENDING => "PENDING",
        ACK_SERVER => "SERVER",
        ACK_DEVICE => "DEVICE",
        ACK_READ => "READ",
        ACK_PLAYED => "PLAYED",
        _ => "UNKNOWN",
    }
}

/// GOWS `shouldProcessIncomingMessage`: reactions, poll votes, event
/// responses and protocol messages have their own events; key distribution
/// alone carries nothing.
pub fn is_regular(message: &proto::Message) -> bool {
    let base = msgx::unwrap(message);
    if base.reaction_message.as_option().is_some()
        || base.poll_update_message.as_option().is_some()
        || base.enc_event_response_message.as_option().is_some()
        || base.protocol_message.as_option().is_some()
    {
        return false;
    }
    let only_key_distribution = base.sender_key_distribution_message.as_option().is_some()
        && base.conversation.is_none()
        && !has_content_besides_key_distribution(base);
    !only_key_distribution
}

fn has_content_besides_key_distribution(base: &proto::Message) -> bool {
    match serde_json::to_value(base) {
        Ok(Value::Object(map)) => map.iter().any(|(k, v)| {
            k != "sender_key_distribution_message" && k != "message_context_info" && !v.is_null()
        }),
        _ => true,
    }
}

/// GOWS `extractBody` (NOWEB's `extractBody` over the normalized content).
pub fn body(message: &proto::Message) -> Option<String> {
    let base = msgx::unwrap(message);
    if let Some(t) = base.conversation.as_deref().filter(|t| !t.is_empty()) {
        return Some(t.to_owned());
    }
    if let Some(t) = base
        .extended_text_message
        .as_option()
        .and_then(|e| e.text.as_deref())
        .filter(|t| !t.is_empty())
    {
        return Some(t.to_owned());
    }
    if let Some(c) = msgx::caption(base) {
        return Some(c.to_owned());
    }
    if let Some(edited) = base
        .protocol_message
        .as_option()
        .and_then(|p| p.edited_message.as_option())
        && let Some(b) = body(edited)
    {
        return Some(b);
    }
    if let Some(t) = base
        .template_button_reply_message
        .as_option()
        .and_then(|r| r.selected_display_text.as_deref())
        .filter(|t| !t.is_empty())
    {
        return Some(t.to_owned());
    }
    if let Some(proto::message::buttons_response_message::Response::SelectedDisplayText(t)) = base
        .buttons_response_message
        .as_option()
        .and_then(|r| r.response.as_ref())
        && !t.is_empty()
    {
        return Some(t.clone());
    }
    if let Some(list) = base.list_message.as_option() {
        let parts: Vec<&str> = [&list.title, &list.description, &list.footer_text]
            .into_iter()
            .filter_map(|p| p.as_deref().filter(|s| !s.is_empty()))
            .collect();
        return Some(parts.join("\n"));
    }
    if let Some(list) = base.list_response_message.as_option() {
        let parts: Vec<&str> = [&list.title, &list.description]
            .into_iter()
            .filter_map(|p| p.as_deref().filter(|s| !s.is_empty()))
            .collect();
        return Some(parts.join("\n"));
    }
    None
}

/// The downloadable media of a message: (kind, mimetype, filename).
pub struct MediaInfo<'a> {
    pub source: &'a dyn crate::wa::sdk::download::Downloadable,
    pub mimetype: String,
    pub filename: Option<String>,
}

/// GOWS `extractMediaContent`.
pub fn media(message: &proto::Message) -> Option<MediaInfo<'_>> {
    let base = msgx::unwrap(message);
    if let Some(m) = base.document_message.as_option() {
        return Some(MediaInfo {
            source: m,
            mimetype: m.mimetype.clone().unwrap_or_default(),
            filename: m.file_name.clone().filter(|f| !f.is_empty()),
        });
    }
    if let Some(m) = base.image_message.as_option() {
        return Some(MediaInfo {
            source: m,
            mimetype: m.mimetype.clone().unwrap_or_default(),
            filename: None,
        });
    }
    if let Some(m) = base
        .video_message
        .as_option()
        .or_else(|| base.ptv_message.as_option())
    {
        return Some(MediaInfo {
            source: m,
            mimetype: m.mimetype.clone().unwrap_or_default(),
            filename: None,
        });
    }
    if let Some(m) = base.audio_message.as_option() {
        return Some(MediaInfo {
            source: m,
            mimetype: m.mimetype.clone().unwrap_or_default(),
            filename: None,
        });
    }
    if let Some(m) = base.sticker_message.as_option() {
        return Some(MediaInfo {
            source: m,
            mimetype: m.mimetype.clone().unwrap_or_default(),
            filename: None,
        });
    }
    None
}

/// WAHA `ext(mimetype)` via `mime.extension`: `audio/ogg; codecs=opus` → `oga`.
pub fn extension(mimetype: &str) -> String {
    let base = mimetype.split(';').next().unwrap_or_default().trim();
    let preferred = match base {
        "audio/ogg" => Some("oga"),
        "image/jpeg" => Some("jpeg"),
        "video/mp4" => Some("mp4"),
        "audio/mpeg" => Some("mp3"),
        "application/was" => Some("zip"),
        _ => None,
    };
    if let Some(e) = preferred {
        return e.to_owned();
    }
    mime_guess::get_mime_extensions_str(base)
        .and_then(|exts| exts.first())
        .map(|e| (*e).to_owned())
        .unwrap_or_else(|| "bin".to_owned())
}

fn location(message: &proto::Message) -> Option<Value> {
    let base = msgx::unwrap(message);
    let b64 = |b: &Option<Vec<u8>>| {
        b.as_ref()
            .filter(|b| !b.is_empty())
            .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
    };
    if let Some(l) = base.location_message.as_option() {
        return Some(json!({
            "live": false,
            "latitude": l.degrees_latitude.map(|v| v.to_string()),
            "longitude": l.degrees_longitude.map(|v| v.to_string()),
            "name": l.name,
            "address": l.address,
            "url": l.url,
            "description": l.comment,
            "thumbnail": b64(&l.jpeg_thumbnail),
        }));
    }
    if let Some(l) = base.live_location_message.as_option() {
        return Some(json!({
            "live": true,
            "latitude": l.degrees_latitude.map(|v| v.to_string()),
            "longitude": l.degrees_longitude.map(|v| v.to_string()),
            "description": l.caption,
            "thumbnail": b64(&l.jpeg_thumbnail),
        }));
    }
    None
}

fn vcards(message: &proto::Message) -> Option<Vec<String>> {
    let base = msgx::unwrap(message);
    if let Some(c) = base.contact_message.as_option() {
        return Some(vec![c.vcard.clone().unwrap_or_default()]);
    }
    if let Some(a) = base.contacts_array_message.as_option() {
        return Some(
            a.contacts
                .iter()
                .map(|c| c.vcard.clone().unwrap_or_default())
                .collect(),
        );
    }
    None
}

/// GOWS `extractReplyTo`.
fn reply_to(message: &proto::Message) -> Option<Value> {
    let ci = msgx::context_info(msgx::unwrap(message))?;
    let quoted = ci.quoted_message.as_option()?;
    let mut id = ci.stanza_id.clone().unwrap_or_default();
    if ci.remote_jid.as_deref() == Some("status@broadcast")
        && let Some(i) = id.find("__part__").filter(|i| *i > 0)
    {
        id.truncate(i);
    }
    Some(json!({
        "id": id,
        "participant": ids::to_cus_opt(ci.participant.as_deref()),
        "body": body(quoted),
        "hasMedia": media(quoted).is_some(),
        "media": Value::Null,
        "_data": proto_json(quoted),
    }))
}

/// A proto value as whatsmeow-style JSON: camelCase keys, empty values
/// dropped, bytes as base64.
pub fn proto_json<T: serde::Serialize>(value: &T) -> Value {
    fn camel(key: &str) -> String {
        let mut out = String::with_capacity(key.len());
        let mut upper = false;
        for c in key.chars() {
            if c == '_' {
                upper = true;
            } else if upper {
                out.extend(c.to_uppercase());
                upper = false;
            } else {
                out.push(c);
            }
        }
        out
    }
    fn is_bytes(items: &[Value]) -> bool {
        items.len() >= 8
            && items
                .iter()
                .all(|v| v.as_u64().is_some_and(|n| n <= u8::MAX as u64))
    }
    fn clean(v: Value) -> Option<Value> {
        match v {
            Value::Null => None,
            Value::Object(map) => {
                let out: Map<String, Value> = map
                    .into_iter()
                    .filter_map(|(k, v)| clean(v).map(|v| (camel(&k), v)))
                    .collect();
                (!out.is_empty()).then_some(Value::Object(out))
            }
            Value::Array(items) if items.is_empty() => None,
            Value::Array(items) if is_bytes(&items) => {
                let bytes: Vec<u8> = items
                    .iter()
                    .filter_map(|v| v.as_u64())
                    .map(|n| n as u8)
                    .collect();
                Some(Value::String(
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                ))
            }
            Value::Array(items) => {
                Some(Value::Array(items.into_iter().filter_map(clean).collect()))
            }
            other => Some(other),
        }
    }
    serde_json::to_value(value)
        .ok()
        .and_then(clean)
        .unwrap_or(Value::Null)
}

/// The GOWS `_data` for a message: the whatsmeow event (`Info` + `Message`).
fn raw_data(m: &IncomingMessage, is_group: bool) -> Value {
    json!({
        "Info": {
            "Chat": m.chat.to_string(),
            "Sender": m.sender.to_string(),
            "SenderAlt": m.sender_alt.as_ref().map(ToString::to_string).unwrap_or_default(),
            "IsFromMe": m.is_from_me,
            "IsGroup": is_group,
            "ID": m.id,
            "PushName": m.push_name,
            "Timestamp": crate::events::rfc3339(m.timestamp),
            "VerifiedName": m.verified_name,
        },
        "Message": proto_json(&*m.message),
    })
}

/// Where the message came from (`MessageSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Sent through this API.
    Api,
    /// Received, or sent from the phone or another linked device.
    App,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::App => "app",
        }
    }
}

/// GOWS `toWAMessage` without media (`media: null`).
pub fn wa_message(m: &IncomingMessage, source: Source) -> Map<String, Value> {
    let chat = m.chat.to_string();
    let sender = m.sender.to_string();
    let is_group = ids::has_participant(&chat);
    // GOWS marks own messages ServerAck and others DeliveryAck.
    let ack = if m.is_from_me { ACK_SERVER } else { ACK_DEVICE };
    let participant = is_group.then(|| ids::to_cus(&sender));
    let mut out = Map::new();
    out.insert(
        "id".into(),
        ids::build_message_id(&chat, &m.id, m.is_from_me, is_group, &sender).into(),
    );
    out.insert("timestamp".into(), m.timestamp.into());
    out.insert("from".into(), ids::to_cus(&chat).into());
    out.insert("fromMe".into(), m.is_from_me.into());
    out.insert("source".into(), source.as_str().into());
    out.insert("body".into(), body(&m.message).into());
    out.insert("to".into(), participant.clone().into());
    out.insert("participant".into(), participant.into());
    out.insert("hasMedia".into(), media(&m.message).is_some().into());
    out.insert("media".into(), Value::Null);
    out.insert("mediaUrl".into(), Value::Null);
    out.insert("ack".into(), ack.into());
    out.insert("location".into(), location(&m.message).into());
    out.insert("vCards".into(), vcards(&m.message).into());
    out.insert("ackName".into(), ack_name(ack).into());
    out.insert("replyTo".into(), reply_to(&m.message).into());
    out.insert("isGroupStatus".into(), false.into());
    out.insert("_data".into(), raw_data(m, is_group));
    out
}

/// Download a message's media into `{dir}/{session}/{id}.{ext}` and return
/// WAHA's `WAMedia` (`{url, mimetype, filename}`, or with `error`).
pub async fn download_media(
    client: &Client,
    message: &proto::Message,
    serialized_id: &str,
    session: &str,
    files_dir: &Path,
    base_url: &str,
) -> Option<Value> {
    let info = media(message)?;
    let ext = extension(&info.mimetype);
    let session_key = crate::device::storage_key(session);
    let file = format!("{serialized_id}.{ext}");
    let path = files_dir.join(&session_key).join(&file);
    let url = format!(
        "{base_url}/api/files/{}/{}",
        percent_encoding::utf8_percent_encode(&session_key, percent_encoding::NON_ALPHANUMERIC),
        percent_encoding::utf8_percent_encode(&file, FILE_SET),
    );
    let mut out = json!({
        "url": Value::Null,
        "mimetype": info.mimetype,
        "filename": info.filename,
    });
    if !path.exists() {
        let saved = async {
            use crate::wa::sdk::download::DownloadLimits;
            let bytes = client
                .download(info.source, DownloadLimits::default())
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&path, &bytes).await?;
            anyhow::Ok(())
        }
        .await;
        if let Err(error) = saved {
            tracing::error!(id = serialized_id, %error, "Error processing media for message");
            out["error"] = json!({"message": error.to_string(), "details": format!("{error:#}")});
            return Some(out);
        }
    }
    out["url"] = url.into();
    Some(out)
}

/// Characters escaped in a media file name (ids carry `@` and `_`).
const FILE_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'@')
    .remove(b'_')
    .remove(b'.')
    .remove(b'-');

/// A stored message as `WAMessage` (history endpoints). The store keeps no
/// full proto: `body` is the stored text, `location`/`vCards` are absent,
/// `replyTo` carries only the quoted id and author. `ack` is the latest
/// receipt seen for own messages (`SERVER` when none), `DEVICE` for others.
pub fn stored_wa_message(
    row: &crate::storage::chat::Message,
    me: Option<&str>,
    ack: Option<i64>,
) -> Map<String, Value> {
    let chat = row.chat_jid.as_str();
    let is_group = ids::has_participant(chat);
    let sender = if row.is_from_me && !is_group {
        me.unwrap_or(&row.sender)
    } else {
        &row.sender
    };
    let ack = if row.is_from_me {
        ack.unwrap_or(ACK_SERVER)
    } else {
        ACK_DEVICE
    };
    let participant = is_group.then(|| ids::to_cus(sender));
    let has_media = !row.media_type.is_empty() && row.media_type != "call";
    let reply_to = serde_json::from_str::<Value>(&row.context_metadata)
        .ok()
        .and_then(|v| {
            let id = v.get("replied_to_id")?.as_str()?.to_owned();
            let participant = v
                .get("replied_to_sender")
                .and_then(Value::as_str)
                .map(ids::to_cus);
            Some(json!({
                "id": id,
                "participant": participant,
                "body": null,
                "hasMedia": false,
                "media": null,
                "_data": {},
            }))
        });
    let mut out = Map::new();
    out.insert(
        "id".into(),
        ids::build_message_id(chat, &row.id, row.is_from_me, is_group, sender).into(),
    );
    out.insert("timestamp".into(), row.timestamp.into());
    out.insert("from".into(), ids::to_cus(chat).into());
    out.insert("fromMe".into(), row.is_from_me.into());
    out.insert("source".into(), Source::App.as_str().into());
    out.insert(
        "body".into(),
        Some(row.content.clone()).filter(|c| !c.is_empty()).into(),
    );
    out.insert("to".into(), participant.clone().into());
    out.insert("participant".into(), participant.into());
    out.insert("hasMedia".into(), has_media.into());
    out.insert("media".into(), Value::Null);
    out.insert("mediaUrl".into(), Value::Null);
    out.insert("ack".into(), ack.into());
    out.insert("ackName".into(), ack_name(ack).into());
    out.insert("location".into(), Value::Null);
    out.insert("vCards".into(), Value::Null);
    out.insert("replyTo".into(), reply_to.into());
    out.insert("isGroupStatus".into(), false.into());
    out.insert(
        "_data".into(),
        json!({
            "Info": {
                "Chat": chat,
                "Sender": row.sender,
                "IsFromMe": row.is_from_me,
                "IsGroup": is_group,
                "ID": row.id,
                "Timestamp": crate::events::rfc3339(row.timestamp),
            },
            "MediaType": row.media_type,
            "Filename": row.filename,
        }),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wa::Jid;
    use std::{str::FromStr, sync::Arc};

    fn incoming(
        chat: &str,
        sender: &str,
        from_me: bool,
        message: proto::Message,
    ) -> IncomingMessage {
        IncomingMessage {
            id: "AAA".into(),
            chat: Jid::from_str(chat).unwrap(),
            sender: Jid::from_str(sender).unwrap(),
            is_from_me: from_me,
            push_name: "Alice".into(),
            timestamp: 1_700_000_000,
            verified_name: None,
            verified_level: None,
            is_business: false,
            sender_alt: None,
            admin_revoke: false,
            message: Arc::new(message),
        }
    }

    fn text(t: &str) -> proto::Message {
        let mut m = proto::Message::default();
        m.conversation = Some(t.into());
        m
    }

    #[test]
    fn direct_text_message() {
        let m = incoming(
            "111@s.whatsapp.net",
            "111@s.whatsapp.net",
            false,
            text("hello"),
        );
        let v = Value::Object(wa_message(&m, Source::App));
        assert_eq!(v["id"], "false_111@c.us_AAA");
        assert_eq!(v["from"], "111@c.us");
        assert_eq!(v["to"], Value::Null);
        assert_eq!(v["participant"], Value::Null);
        assert_eq!(v["body"], "hello");
        assert_eq!(v["hasMedia"], false);
        assert_eq!(v["ack"], 2);
        assert_eq!(v["ackName"], "DEVICE");
        assert_eq!(v["source"], "app");
        assert_eq!(v["timestamp"], 1_700_000_000);
        assert_eq!(v["_data"]["Info"]["PushName"], "Alice");
        assert_eq!(v["_data"]["Message"]["conversation"], "hello");
    }

    #[test]
    fn group_message_from_me() {
        let m = incoming("1-2@g.us", "999:3@s.whatsapp.net", true, text("hi"));
        let v = Value::Object(wa_message(&m, Source::Api));
        assert_eq!(v["id"], "true_1-2@g.us_AAA_999@c.us");
        assert_eq!(v["from"], "1-2@g.us");
        assert_eq!(v["to"], "999@c.us");
        assert_eq!(v["participant"], "999@c.us");
        assert_eq!(v["ack"], 1);
        assert_eq!(v["source"], "api");
    }

    #[test]
    fn regular_filter_and_body() {
        let mut reaction = proto::Message::default();
        reaction.reaction_message =
            crate::wa::sdk::protobuf::MessageField::some(Default::default());
        assert!(!is_regular(&reaction));
        assert!(is_regular(&text("x")));

        let mut img = proto::Message::default();
        let mut i = proto::message::ImageMessage::default();
        i.caption = Some("cap".into());
        i.mimetype = Some("image/jpeg".into());
        img.image_message = crate::wa::sdk::protobuf::MessageField::some(i);
        assert_eq!(body(&img).as_deref(), Some("cap"));
        assert!(media(&img).is_some());
        assert_eq!(extension("audio/ogg; codecs=opus"), "oga");
        assert_eq!(extension("image/jpeg"), "jpeg");
        assert_eq!(extension("application/pdf"), "pdf");
    }

    #[test]
    fn proto_json_is_camel_and_compact() {
        let mut m = proto::Message::default();
        let mut e = proto::message::ExtendedTextMessage::default();
        e.text = Some("t".into());
        m.extended_text_message = crate::wa::sdk::protobuf::MessageField::some(e);
        let v = proto_json(&m);
        assert_eq!(v, json!({"extendedTextMessage": {"text": "t"}}));
    }
}
