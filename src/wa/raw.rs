//! `payload.raw` of message webhooks (GOWA `rawMessagePayload`,
//! `WHATSAPP_WEBHOOK_INCLUDE_RAW`): the message info in whatsmeow's
//! `types.MessageInfo` JSON shape (Go field names) and the message as
//! protojson.
//!
//! protojson needs the message schema at run time. `whatsapp.desc` is the
//! descriptor set waproto generates its types from, copied from the SDK at
//! the pinned rev (`waproto/src/whatsapp.desc`); refresh it whenever the
//! SDK rev changes.

use std::sync::LazyLock;

use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, SerializeOptions};
use serde_json::{Map, Value, json};

use super::{
    Jid, message as msgx, proto,
    sdk::{
        protobuf::Message as _,
        wacore::types::message::{AddressingMode, MessageInfo},
    },
};

static MESSAGE: LazyLock<Option<MessageDescriptor>> = LazyLock::new(|| {
    DescriptorPool::decode(&include_bytes!("whatsapp.desc")[..])
        .inspect_err(|error| tracing::error!(%error, "invalid vendored whatsapp.desc"))
        .ok()?
        .get_message_by_name("whatsapp.Message")
});

/// The unwrapped message as protojson (lowerCamelCase names, bytes as
/// base64, 64-bit integers as strings, enums by name), without group
/// sender-key distributions. `None` when it cannot be converted.
pub fn message_json(message: &proto::Message) -> Option<Value> {
    let mut msg = msgx::strip_outer_for_raw(message).clone();
    msg.sender_key_distribution_message = Default::default();
    msg.fast_ratchet_key_sender_key_distribution_message = Default::default();
    let descriptor = MESSAGE.as_ref()?.clone();
    let dynamic = DynamicMessage::decode(descriptor, msg.encode_to_vec().as_slice())
        .inspect_err(|error| tracing::warn!(%error, "omitting raw message content"))
        .ok()?;
    let options = SerializeOptions::new().skip_default_fields(true);
    dynamic
        .serialize_with_options(serde_json::value::Serializer, &options)
        .inspect_err(|error| tracing::warn!(%error, "omitting raw message content"))
        .ok()
}

/// Go's `time.Time` JSON (RFC 3339 with the nanoseconds it has), in UTC.
fn go_time(secs: i64) -> Value {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
        .unwrap_or_else(|| "0001-01-01T00:00:00Z".to_owned())
        .into()
}

/// A Go `types.JID`: its string form, `""` when empty.
fn jid(j: Option<&Jid>) -> Value {
    j.map(ToString::to_string).unwrap_or_default().into()
}

/// whatsmeow `types.MessageInfo` for the fields a sent message has
/// (GOWA `ForwardSentMessage`): every other field at its zero value.
pub fn sent_info_json(
    chat: &Jid,
    sender: &Jid,
    id: &str,
    push_name: &str,
    timestamp: i64,
) -> Value {
    let chat = chat.to_non_ad();
    let mut info = base_info();
    info.insert("Chat".into(), jid(Some(&chat)));
    info.insert("Sender".into(), jid(Some(sender)));
    info.insert("IsFromMe".into(), true.into());
    info.insert("IsGroup".into(), crate::wa::jid::is_group(&chat).into());
    info.insert("ID".into(), id.into());
    info.insert("PushName".into(), push_name.into());
    info.insert("Timestamp".into(), go_time(timestamp));
    Value::Object(info)
}

fn base_info() -> Map<String, Value> {
    let zero_time = "0001-01-01T00:00:00Z";
    let Value::Object(info) = json!({
        "Chat": "",
        "Sender": "",
        "IsFromMe": false,
        "IsGroup": false,
        "AddressingMode": "",
        "SenderAlt": "",
        "RecipientAlt": "",
        "BroadcastListOwner": "",
        "BroadcastRecipients": null,
        "ID": "",
        "ServerID": 0,
        "Type": "",
        "PushName": "",
        "Timestamp": zero_time,
        "Category": "",
        "Multicast": false,
        "MediaType": "",
        "Edit": "",
        "MsgBotInfo": {
            "EditType": "",
            "EditTargetID": "",
            "EditSenderTimestampMS": zero_time,
            "ClientThreadID": "",
        },
        "MsgMetaInfo": {
            "TargetID": "",
            "TargetSender": "",
            "TargetChat": "",
            "DeprecatedLIDSession": null,
            "ThreadMessageID": "",
            "ThreadMessageSenderJID": "",
        },
        "StanzaTag": "",
        "VerifiedName": null,
        "DeviceSentMeta": null,
    }) else {
        unreachable!()
    };
    info
}

/// whatsmeow `types.MessageInfo` of a received message.
pub fn info_json(info: &MessageInfo) -> Value {
    let src = &info.source;
    let mut out = base_info();
    out.insert("Chat".into(), jid(Some(&src.chat)));
    out.insert("Sender".into(), jid(Some(&src.sender)));
    out.insert("IsFromMe".into(), src.is_from_me.into());
    out.insert("IsGroup".into(), src.is_group.into());
    out.insert(
        "AddressingMode".into(),
        match src.addressing_mode {
            Some(AddressingMode::Pn) => "pn",
            Some(AddressingMode::Lid) => "lid",
            None => "",
        }
        .into(),
    );
    out.insert("SenderAlt".into(), jid(src.sender_alt.as_ref()));
    out.insert("RecipientAlt".into(), jid(src.recipient_alt.as_ref()));
    out.insert(
        "BroadcastListOwner".into(),
        jid(src.broadcast_list_owner.as_ref()),
    );
    if !info.bcl_participants.is_empty() {
        out.insert(
            "BroadcastRecipients".into(),
            info.bcl_participants
                .iter()
                .map(|p| {
                    let (lid, pn) = if p.is_lid() {
                        (jid(Some(p)), "".into())
                    } else {
                        ("".into(), jid(Some(p)))
                    };
                    json!({"LID": lid, "PN": pn})
                })
                .collect(),
        );
    }
    out.insert("ID".into(), info.id.to_string().into());
    out.insert(
        "ServerID".into(),
        info.newsletter_server_id
            .map_or_else(|| json!(info.server_id), |id| json!(id)),
    );
    out.insert(
        "Type".into(),
        info.r#type.as_ref().map_or("", |t| t.as_str()).into(),
    );
    out.insert("PushName".into(), info.push_name.to_string().into());
    out.insert("Timestamp".into(), go_time(info.timestamp.as_secs()));
    out.insert("Category".into(), info.category.as_str().into());
    out.insert("Multicast".into(), info.multicast.into());
    out.insert(
        "MediaType".into(),
        info.media_type.as_ref().map_or("", |m| m.as_str()).into(),
    );
    out.insert("Edit".into(), info.edit.as_str().into());
    if let Some(bot) = info.bot_info.as_deref() {
        out.insert(
            "MsgBotInfo".into(),
            json!({
                "EditType": bot.edit_type.as_ref().map_or("", |t| t.as_str()),
                "EditTargetID": bot.edit_target_id.as_ref().map(ToString::to_string).unwrap_or_default(),
                "EditSenderTimestampMS": bot
                    .edit_sender_timestamp_ms
                    .as_ref()
                    .map_or_else(|| go_time(i64::MIN), |t| go_time(t.as_secs())),
                "ClientThreadID": "",
            }),
        );
    }
    if let Some(meta) = info.meta_info.as_deref() {
        out.insert(
            "MsgMetaInfo".into(),
            json!({
                "TargetID": meta.target_id.as_deref().unwrap_or_default(),
                "TargetSender": jid(meta.target_sender.as_ref()),
                "TargetChat": "",
                "DeprecatedLIDSession": null,
                "ThreadMessageID": "",
                "ThreadMessageSenderJID": "",
            }),
        );
    }
    out.insert(
        "StanzaTag".into(),
        if info.is_status_stanza {
            "status"
        } else {
            "message"
        }
        .into(),
    );
    if let Some(v) = info.verified_name.as_deref() {
        let mut details = Map::new();
        if let Some(serial) = v.serial.as_deref().and_then(|s| s.parse::<u64>().ok()) {
            details.insert("serial".into(), serial.into());
        }
        if let Some(issuer) = v.issuer.as_deref() {
            details.insert("issuer".into(), issuer.into());
        }
        if let Some(name) = v.name.as_deref() {
            details.insert("verifiedName".into(), name.into());
        }
        out.insert(
            "VerifiedName".into(),
            json!({
                "Certificate": null,
                "Details": details,
                "VerifiedLevel": info.verified_level.as_deref().unwrap_or_default(),
                "Version": 0,
                "HostStorage": 0,
                "ActualActors": 0,
            }),
        );
    }
    if let Some(meta) = info.device_sent_meta.as_deref() {
        out.insert(
            "DeviceSentMeta".into(),
            json!({"DestinationJID": meta.destination_jid, "Phash": meta.phash}),
        );
    }
    Value::Object(out)
}

/// GOWA `payload.raw`.
pub fn raw_payload(info: Value, message: &proto::Message) -> Value {
    let mut raw = Map::new();
    raw.insert("info".into(), info);
    if let Some(message) = message_json(message) {
        raw.insert("message".into(), message);
    }
    Value::Object(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wa::sdk::protobuf::MessageField;

    #[test]
    fn message_is_protojson_of_the_unwrapped_message() {
        let mut ext = proto::message::ExtendedTextMessage::default();
        ext.text = Some("Hi, I saw your ad".into());
        let mut ctx = proto::ContextInfo::default();
        ctx.conversion_source = Some("FB_Ads".into());
        ext.context_info = MessageField::some(ctx);
        let mut inner = proto::Message::default();
        inner.extended_text_message = MessageField::some(ext);
        // A device-sent wrapper is dropped, like the parsed payload.
        let mut dsm = proto::message::DeviceSentMessage::default();
        dsm.message = MessageField::some(inner);
        let mut msg = proto::Message::default();
        msg.device_sent_message = MessageField::some(dsm);
        msg.sender_key_distribution_message =
            MessageField::some(proto::message::SenderKeyDistributionMessage::default());

        assert_eq!(
            message_json(&msg).unwrap(),
            json!({"extendedTextMessage": {
                "text": "Hi, I saw your ad",
                "contextInfo": {"conversionSource": "FB_Ads"}
            }})
        );
    }

    #[test]
    fn bytes_int64_and_enums_follow_protojson() {
        let mut image = proto::message::ImageMessage::default();
        image.media_key = Some(vec![1, 2, 3]);
        image.file_length = Some(1234);
        image.media_key_timestamp = Some(1_700_000_000);
        let mut msg = proto::Message::default();
        msg.image_message = MessageField::some(image);
        let mut proto_msg = proto::message::ProtocolMessage::default();
        proto_msg.r#type = Some(proto::message::protocol_message::Type::REVOKE);
        let mut revoke = proto::Message::default();
        revoke.protocol_message = MessageField::some(proto_msg);

        let json = message_json(&msg).unwrap();
        assert_eq!(json["imageMessage"]["mediaKey"], "AQID");
        assert_eq!(json["imageMessage"]["fileLength"], "1234");
        assert_eq!(json["imageMessage"]["mediaKeyTimestamp"], "1700000000");
        assert_eq!(
            message_json(&revoke).unwrap(),
            json!({"protocolMessage": {"type": "REVOKE"}})
        );
    }

    /// `### Raw Message` in `webhook-payload.md`.
    #[test]
    fn raw_matches_doc() {
        let doc = include_str!("../../docs/upstream/webhook-payload.md");
        let start = doc.find("### Raw Message\n").unwrap();
        let block = &doc[start..];
        let open = block.find("```json\n").unwrap() + 8;
        let close = block[open..].find("```").unwrap() + open;
        let example: Value = serde_json::from_str(&block[open..close]).unwrap();
        let expected = &example["payload"]["raw"];

        let mut info = MessageInfo::default();
        info.source.chat = "628123456789@s.whatsapp.net".parse().unwrap();
        info.source.sender = "628123456789@s.whatsapp.net".parse().unwrap();
        info.id = "3EB0C127D7BACC83D6A1".into();
        info.push_name = "John Doe".into();
        info.timestamp = crate::wa::sdk::wacore::time::from_secs(1_797_584_400).unwrap();
        let mut ext = proto::message::ExtendedTextMessage::default();
        ext.text = Some("Hi, I saw your ad".into());
        let mut ctx = proto::ContextInfo::default();
        ctx.conversion_source = Some("FB_Ads".into());
        ext.context_info = MessageField::some(ctx);
        let mut msg = proto::Message::default();
        msg.extended_text_message = MessageField::some(ext);

        let raw = raw_payload(info_json(&info), &msg);
        assert_eq!(raw["message"], expected["message"]);
        // The doc's `info` is shortened: each field it shows must match.
        for (key, value) in expected["info"].as_object().unwrap() {
            assert_eq!(&raw["info"][key], value, "{key}");
        }
        assert_eq!(raw["info"].as_object().unwrap().len(), 23);
    }

    #[test]
    fn sent_info_has_every_message_info_field() {
        let info = sent_info_json(
            &"628123@s.whatsapp.net".parse().unwrap(),
            &"628999@s.whatsapp.net".parse().unwrap(),
            "3EB0",
            "Me",
            1_766_048_400,
        );
        assert_eq!(info["Chat"], "628123@s.whatsapp.net");
        assert_eq!(info["IsFromMe"], true);
        assert_eq!(info["Timestamp"], "2025-12-18T09:00:00Z");
        assert_eq!(info["VerifiedName"], Value::Null);
        assert_eq!(info.as_object().unwrap().len(), 23);
    }
}
