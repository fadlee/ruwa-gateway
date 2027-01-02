//! Message and message-deletion webhook payloads.

use std::collections::HashSet;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::{
    IncomingMessage, MESSAGE, MESSAGE_DELETED, MESSAGE_EDITED, MESSAGE_REACTION, MESSAGE_REVOKED,
    MediaRef, Resolver, envelope, from_fields, normalize, rfc3339,
};
use crate::wa::{
    self, Jid, business, message as msgx,
    metadata::{self, insert_filled, insert_nonzero, insert_some},
    proto,
};

/// Build `(event_name, payload)` for a message (GOWA `buildEventPayload`).
pub async fn message_payload<R: Resolver>(
    r: &R,
    m: &IncomingMessage,
) -> (&'static str, Map<String, Value>) {
    let mut p = Map::new();
    let msg = msgx::unwrap(&m.message);

    p.insert("id".into(), m.id.clone().into());
    p.insert("timestamp".into(), rfc3339(m.timestamp).into());
    p.insert("is_from_me".into(), m.is_from_me.into());
    from_fields(r, &m.chat, &m.sender, &mut p).await;
    p.insert(
        "sender_display_name".into(),
        r.display_name(&m.sender, m.is_from_me, &m.push_name)
            .await
            .into(),
    );
    if !m.push_name.is_empty() {
        p.insert("from_name".into(), m.push_name.clone().into());
    }
    if !m.is_from_me && m.is_business {
        p.insert("is_business".into(), true.into());
        if let Some(name) = m.verified_name.as_deref().filter(|n| !n.is_empty()) {
            p.insert("verified_name".into(), name.into());
        }
        if let Some(level) = m.verified_level.as_deref().filter(|l| !l.is_empty()) {
            p.insert("verified_level".into(), level.into());
        }
    }

    if let Some(pm) = msg.protocol_message.as_option() {
        use proto::message::protocol_message::Type;
        match pm.r#type {
            Some(Type::Revoke) => {
                if let Some(key) = pm.key.as_option() {
                    p.insert(
                        "revoked_message_id".into(),
                        key.id.clone().unwrap_or_default().into(),
                    );
                    p.insert(
                        "revoked_from_me".into(),
                        key.from_me.unwrap_or(false).into(),
                    );
                    if let Some(chat) = key.remote_jid.as_deref().filter(|c| !c.is_empty()) {
                        p.insert("revoked_chat".into(), chat.into());
                    }
                }
                return (MESSAGE_REVOKED, p);
            }
            Some(Type::MessageEdit) => {
                if let Some(key) = pm.key.as_option() {
                    p.insert(
                        "original_message_id".into(),
                        key.id.clone().unwrap_or_default().into(),
                    );
                }
                if let Some(edited) = pm.edited_message.as_option()
                    && let Some(body) = msgx::text(edited)
                {
                    p.insert("body".into(), body.into());
                }
                return (MESSAGE_EDITED, p);
            }
            _ => {}
        }
    }

    if let Some(reaction) = msg.reaction_message.as_option() {
        p.insert(
            "reaction".into(),
            reaction.text.clone().unwrap_or_default().into(),
        );
        if let Some(key) = reaction.key.as_option() {
            p.insert(
                "reacted_message_id".into(),
                key.id.clone().unwrap_or_default().into(),
            );
        }
        return (MESSAGE_REACTION, p);
    }

    // Body: text, else the rendered business message or reply, else media
    // caption (GOWA `buildMessageBody`).
    let body = msgx::text(msg)
        .map(str::to_owned)
        .or_else(|| business::text(msg))
        .or_else(|| msgx::caption(msg).map(str::to_owned));
    if let Some(body) = body {
        p.insert("body".into(), replace_lid_mentions(r, &body).await.into());
    }
    if let Some(ci) = msgx::context_info(msg) {
        if let Some(id) = ci.stanza_id.as_deref().filter(|s| !s.is_empty()) {
            p.insert("replied_to_id".into(), id.into());
        }
        if let Some(quoted) = ci
            .quoted_message
            .as_option()
            .map(msgx::extract_text)
            .filter(|t| !t.is_empty())
        {
            p.insert("quoted_body".into(), quoted.into());
        }
        if let Some(sender) = ci
            .participant
            .as_deref()
            .and_then(|s| wa::jid::parse_jid(s).ok())
        {
            if sender.is_lid() {
                p.insert(
                    "replied_to_sender_lid".into(),
                    wa::jid::non_ad_string(&sender).into(),
                );
            }
            p.insert(
                "replied_to_sender".into(),
                normalize(r, &sender).await.to_string().into(),
            );
        }
        mention_fields(r, &ci.mentioned_jid, &mut p).await;
        if ci.non_jid_mentions.unwrap_or(0) > 0 {
            p.insert("mentions_everyone".into(), true.into());
        }
        if !ci.group_mentions.is_empty() {
            let mut seen_gm = HashSet::new();
            let mut gms = Vec::new();
            for gm in &ci.group_mentions {
                if let Some(gjid) = gm.group_jid.as_deref().filter(|s| !s.is_empty())
                    && seen_gm.insert(gjid.to_owned())
                {
                    gms.push(Value::String(gjid.to_owned()));
                }
            }
            if !gms.is_empty() {
                p.insert("group_mentions".into(), Value::Array(gms));
            }
        }
    }
    if msgx::is_view_once(&m.message) {
        p.insert("view_once".into(), true.into());
    }
    if msgx::is_forwarded(&m.message) {
        p.insert("forwarded".into(), true.into());
    }
    let group_status = msgx::is_group_status(&m.message);
    if group_status {
        p.insert("is_group_status".into(), true.into());
    }
    let download =
        r.auto_download() && !(r.ignore_status_media() && (is_status(&m.chat) || group_status));
    media_fields(r, download, msg, &mut p).await;
    other_types(msg, &mut p);
    business_types(msg, &mut p);
    insert_some(&mut p, "referral", metadata::referral(msg));
    insert_some(&mut p, "album_id", metadata::album_id(&m.message));
    insert_some(&mut p, "association", metadata::association(&m.message));
    insert_some(&mut p, "media_info", metadata::media(msg));
    if let Some(ci) = msgx::context_info(msg) {
        insert_some(&mut p, "conversion", metadata::conversion(ci));
        insert_nonzero(&mut p, "forwarding_score", ci.forwarding_score);
        insert_nonzero(&mut p, "expiration", ci.expiration);
        let jids = mentioned_jids(r, &ci.mentioned_jid).await;
        insert_some(&mut p, "mentioned_jids", non_empty(jids));
    }
    if let Some(poll) = super::poll::prepare(r, m).await {
        if !p.contains_key("body") {
            p.insert("body".into(), poll.body().into());
        }
        p.insert("poll".into(), poll.to_value());
    }
    (MESSAGE, p)
}

/// GOWA `buildMediaFields`. With auto-download: a path string, or
/// `{path, caption}` when there is a caption (audio/sticker: path only).
/// Without: `{url, ...}`. A failed download leaves the key out.
async fn media_fields<R: Resolver>(
    r: &R,
    download: bool,
    msg: &proto::Message,
    p: &mut Map<String, Value>,
) {
    async fn put<R: Resolver>(
        r: &R,
        download: bool,
        p: &mut Map<String, Value>,
        key: &str,
        media: MediaRef<'_>,
        caption: Option<&str>,
        fallback: Value,
    ) {
        if !download {
            p.insert(key.into(), fallback);
            return;
        }
        match r.save_media(media).await {
            Ok(path) => {
                let value = match caption.filter(|c| !c.is_empty()) {
                    Some(c) => json!({ "path": path, "caption": c }),
                    None => path.into(),
                };
                p.insert(key.into(), value);
            }
            Err(error) => tracing::error!(%error, "failed to download {key}"),
        }
    }

    if let Some(a) = msg.audio_message.as_option() {
        let fallback = json!({ "url": a.url.clone().unwrap_or_default() });
        put(r, download, p, "audio", MediaRef::Audio(a), None, fallback).await;
    }
    if let Some(d) = msg.document_message.as_option() {
        let fallback = json!({
            "url": d.url.clone().unwrap_or_default(),
            "filename": d.file_name.clone().unwrap_or_default(),
        });
        put(
            r,
            download,
            p,
            "document",
            MediaRef::Document(d),
            d.caption.as_deref(),
            fallback,
        )
        .await;
    }
    if let Some(i) = msg.image_message.as_option() {
        let fallback = json!({
            "url": i.url.clone().unwrap_or_default(),
            "caption": i.caption.clone().unwrap_or_default(),
        });
        put(
            r,
            download,
            p,
            "image",
            MediaRef::Image(i),
            i.caption.as_deref(),
            fallback,
        )
        .await;
    }
    if let Some(s) = msg.sticker_message.as_option() {
        let fallback = json!({ "url": s.url.clone().unwrap_or_default() });
        put(
            r,
            download,
            p,
            "sticker",
            MediaRef::Sticker(s),
            None,
            fallback,
        )
        .await;
    }
    if let Some(v) = msg.video_message.as_option() {
        let fallback = json!({
            "url": v.url.clone().unwrap_or_default(),
            "caption": v.caption.clone().unwrap_or_default(),
        });
        put(
            r,
            download,
            p,
            "video",
            MediaRef::Video(v),
            v.caption.as_deref(),
            fallback,
        )
        .await;
    }
    if let Some(v) = msg.ptv_message.as_option() {
        let fallback = json!({
            "url": v.url.clone().unwrap_or_default(),
            "caption": v.caption.clone().unwrap_or_default(),
        });
        put(
            r,
            download,
            p,
            "video_note",
            MediaRef::Video(v),
            v.caption.as_deref(),
            fallback,
        )
        .await;
    }
    // A carousel can have media on every card, so these are a list of paths.
    // Without auto-download there is nothing usable to list.
    if let Some(im) = msg.interactive_message.as_option().filter(|_| download) {
        let mut paths = Vec::new();
        for media in business::header_media(im) {
            let media = match media {
                business::Media::ImageMessage(m) => MediaRef::Image(m),
                business::Media::VideoMessage(m) => MediaRef::Video(m),
                business::Media::DocumentMessage(m) => MediaRef::Document(m),
                _ => continue,
            };
            match r.save_media(media).await {
                Ok(path) => paths.push(path),
                Err(error) => tracing::error!(%error, "failed to download interactive header"),
            }
        }
        insert_some(p, "interactive_media", non_empty(paths));
    }
}

fn non_empty<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

/// `status@broadcast` (any device suffix), as GOWA `shouldIgnoreImageDownload`.
pub(crate) fn is_status(chat: &Jid) -> bool {
    chat.to_non_ad().to_string() == "status@broadcast"
}

/// Phone number from the first `TEL` line of a vCard (GOWA `ExtractPhoneFromVCard`).
fn vcard_phone(vcard: &str) -> Option<String> {
    vcard
        .lines()
        .find(|l| l.to_ascii_uppercase().starts_with("TEL"))
        .and_then(|l| l.rsplit_once(':'))
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn contact_json(c: &proto::message::ContactMessage) -> Value {
    let vcard = c.vcard.clone().unwrap_or_default();
    let mut v = json!({
        "display_name": c.display_name.clone().unwrap_or_default(),
        "vcard": vcard,
    });
    if let Some(phone) = vcard_phone(&vcard) {
        v["phone_number"] = phone.into();
    }
    v
}

/// GOWA v10 `buildOtherMessageTypes` (contact, contacts array, locations).
fn other_types(msg: &proto::Message, p: &mut Map<String, Value>) {
    if let Some(a) = msg.album_message.as_option() {
        let album = json!({
            "expected_image_count": a.expected_image_count.unwrap_or_default(),
            "expected_video_count": a.expected_video_count.unwrap_or_default(),
        });
        p.insert("album".into(), album);
    }
    if let Some(c) = msg.contact_message.as_option() {
        p.insert("contact".into(), contact_json(c));
    }
    if let Some(arr) = msg.contacts_array_message.as_option() {
        let list: Vec<Value> = arr.contacts.iter().map(contact_json).collect();
        p.insert("contacts_array".into(), Value::Array(list));
    }
    if let Some(l) = msg.location_message.as_option() {
        let mut v = Map::new();
        insert_some(&mut v, "latitude", l.degrees_latitude);
        insert_some(&mut v, "longitude", l.degrees_longitude);
        insert_some(&mut v, "name", l.name.clone());
        insert_some(&mut v, "address", l.address.clone());
        insert_some(&mut v, "url", l.url.clone());
        insert_some(&mut v, "is_live", l.is_live);
        insert_some(&mut v, "accuracy_in_meters", l.accuracy_in_meters);
        insert_some(&mut v, "speed_in_mps", l.speed_in_mps);
        insert_some(
            &mut v,
            "degrees_clockwise_from_magnetic_north",
            l.degrees_clockwise_from_magnetic_north,
        );
        insert_some(&mut v, "comment", l.comment.clone());
        p.insert("location".into(), Value::Object(v));
    }
    if let Some(l) = msg.live_location_message.as_option() {
        let mut v = Map::new();
        insert_some(&mut v, "latitude", l.degrees_latitude);
        insert_some(&mut v, "longitude", l.degrees_longitude);
        insert_some(&mut v, "accuracy_in_meters", l.accuracy_in_meters);
        insert_some(&mut v, "speed_in_mps", l.speed_in_mps);
        insert_some(
            &mut v,
            "degrees_clockwise_from_magnetic_north",
            l.degrees_clockwise_from_magnetic_north,
        );
        insert_some(&mut v, "caption", l.caption.clone());
        insert_some(&mut v, "sequence_number", l.sequence_number);
        insert_some(&mut v, "time_offset", l.time_offset);
        p.insert("live_location".into(), Value::Object(v));
    }
}

/// The WhatsApp Business part of GOWA `buildOtherMessageTypes`, plus
/// `interactive_reply` from `addMessageMetadataFields`.
fn business_types(msg: &proto::Message, p: &mut Map<String, Value>) {
    if let Some(l) = msg.list_message.as_option() {
        p.insert("list".into(), list_json(l));
    }
    if let Some(o) = msg.order_message.as_option() {
        let v = order_json(o);
        if !v.is_empty() {
            p.insert("order".into(), Value::Object(v));
        }
    }
    let objects = [
        ("template", business::template(msg).map(|v| json!(v))),
        ("buttons", business::buttons(msg).map(|v| json!(v))),
        ("product", business::product(msg).map(|v| json!(v))),
        ("selection", business::selection(msg).map(|v| json!(v))),
        (
            "interactive_reply",
            business::interactive_reply(msg).map(|v| json!(v)),
        ),
        (
            "interactive",
            msg.interactive_message
                .as_option()
                .map(|im| business::interactive_summary(im).into()),
        ),
    ];
    for (key, value) in objects {
        insert_some(p, key, value);
    }
}

/// GOWA `buildWebhookList`.
fn list_json(l: &proto::message::ListMessage) -> Value {
    use crate::wa::sdk::protobuf::Enumeration;
    let mut v = Map::new();
    insert_some(&mut v, "title", l.title.clone());
    insert_some(&mut v, "description", l.description.clone());
    insert_some(&mut v, "button_text", l.button_text.clone());
    insert_some(&mut v, "footer_text", l.footer_text.clone());
    insert_some(&mut v, "list_type", l.list_type.map(|t| t.to_i32()));
    if !l.sections.is_empty() {
        let sections: Vec<Value> = l
            .sections
            .iter()
            .map(|s| {
                let rows: Vec<business::Row> = s
                    .rows
                    .iter()
                    .map(|row| business::Row {
                        id: row.row_id.clone().unwrap_or_default(),
                        title: row.title.clone().unwrap_or_default(),
                        description: row.description.clone().unwrap_or_default(),
                    })
                    .collect();
                json!({ "title": s.title.clone().unwrap_or_default(), "rows": rows })
            })
            .collect();
        v.insert("sections".into(), sections.into());
    }
    if let Some(info) = l.product_list_info.as_option() {
        let mut products = Map::new();
        insert_some(
            &mut products,
            "business_owner_jid",
            info.business_owner_jid.clone(),
        );
        if let Some(header) = info.header_image.as_option() {
            insert_some(
                &mut products,
                "header_product_id",
                header.product_id.clone(),
            );
        }
        let sections: Vec<Value> = info
            .product_sections
            .iter()
            .map(|s| {
                let ids: Vec<String> = s
                    .products
                    .iter()
                    .map(|p| p.product_id.clone().unwrap_or_default())
                    .collect();
                json!({ "title": s.title.clone().unwrap_or_default(), "product_ids": ids })
            })
            .collect();
        products.insert("product_sections".into(), sections.into());
        v.insert("product_list_info".into(), Value::Object(products));
    }
    Value::Object(v)
}

/// GOWA `ExtractOrder`.
fn order_json(o: &proto::message::OrderMessage) -> Map<String, Value> {
    use crate::wa::sdk::protobuf::Enumeration;
    let mut v = Map::new();
    insert_filled(&mut v, "order_id", &o.order_id);
    insert_filled(&mut v, "title", &o.order_title);
    insert_filled(&mut v, "message", &o.message);
    insert_some(&mut v, "item_count", o.item_count);
    insert_some(&mut v, "total_amount_1000", o.total_amount1000);
    insert_some(&mut v, "status", o.status.map(|s| s.to_i32()));
    insert_some(&mut v, "surface", o.surface.map(|s| s.to_i32()));
    insert_filled(&mut v, "catalog_type", &o.catalog_type);
    if let Some(key) = o.order_request_message_id.as_option() {
        insert_filled(&mut v, "order_request_message_id", &key.id);
    }
    insert_filled(&mut v, "currency", &o.total_currency_code);
    insert_filled(&mut v, "seller_jid", &o.seller_jid);
    insert_filled(&mut v, "token", &o.token);
    v
}

/// GOWA `normalizeMentionedJIDs`: as sent, except that a known LID becomes
/// its phone JID.
async fn mentioned_jids<R: Resolver>(r: &R, raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for mention in raw.iter().filter(|j| !j.is_empty()) {
        let phone = match mention.parse::<Jid>() {
            Ok(jid) if jid.is_lid() => r.pn_for_lid(&jid).await,
            _ => None,
        };
        out.push(phone.map_or_else(|| mention.clone(), |pn| pn.to_non_ad().to_string()));
    }
    out
}

async fn mention_fields<R: Resolver>(r: &R, raw: &[String], p: &mut Map<String, Value>) {
    let (mut mentions, mut lids) = (Vec::new(), Vec::new());
    let (mut seen, mut seen_lid) = (HashSet::new(), HashSet::new());
    for jid in raw
        .iter()
        .filter(|j| !j.is_empty())
        .filter_map(|j| j.parse::<Jid>().ok())
    {
        if jid.is_lid() {
            let lid = wa::jid::non_ad_string(&jid);
            if seen_lid.insert(lid.clone()) {
                lids.push(lid);
            }
        }
        let resolved = normalize(r, &jid).await.to_string();
        if seen.insert(resolved.clone()) {
            mentions.push(resolved);
        }
    }
    if !mentions.is_empty() {
        p.insert("mentions".into(), json!(mentions));
    }
    if !lids.is_empty() {
        p.insert("mentions_lid".into(), json!(lids));
    }
}

/// Rewrite `@<lid>` tags to `@<phone>` when the mapping is known
/// (GOWA `replaceLIDMentions`, regex `\B@\w+`).
pub(super) async fn replace_lid_mentions<R: Resolver>(r: &R, text: &str) -> String {
    static RE: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"@\w+").unwrap());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in RE.find_iter(text) {
        // `\B@`: the `@` must not follow a word character.
        let preceded_by_word = text[..m.start()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        out.push_str(&text[last..m.start()]);
        let tag = m.as_str();
        let replacement = if preceded_by_word {
            None
        } else {
            let lid = Jid::lid(&tag[1..]);
            r.pn_for_lid(&lid).await.map(|pn| format!("@{}", pn.user))
        };
        out.push_str(replacement.as_deref().unwrap_or(tag));
        last = m.end();
    }
    out.push_str(&text[last..]);
    out
}

/// A message deleted "for me", with the stored copy that was removed.
#[derive(Debug, Clone)]
pub struct DeletedView {
    pub id: String,
    /// Who the event names (participant, else the account, else the chat).
    pub from: Jid,
    /// The chat as the event named it (may be a LID).
    pub event_chat: Jid,
    pub chat_id: String,
    pub content: String,
    pub sender: String,
    pub timestamp: i64,
    pub was_from_me: bool,
    pub media_type: String,
    pub filename: String,
}

/// `message.deleted` (GOWA `createDeletePayload`). Unlike most events it has
/// no top-level `timestamp`; that lives in the payload.
pub async fn message_deleted_envelope<R: Resolver>(
    r: &R,
    d: &DeletedView,
    device_id: &str,
    now: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("deleted_message_id".into(), d.id.clone().into());
    p.insert("timestamp".into(), rfc3339(now).into());
    if d.from.is_lid() {
        p.insert("from_lid".into(), wa::jid::non_ad_string(&d.from).into());
    }
    p.insert(
        "from".into(),
        normalize(r, &d.from).await.to_string().into(),
    );
    p.insert(
        "sender_display_name".into(),
        r.display_name(&d.from, false, "").await.into(),
    );
    if d.event_chat.is_lid() {
        p.insert(
            "chat_lid".into(),
            wa::jid::non_ad_string(&d.event_chat).into(),
        );
    }
    p.insert("chat_id".into(), d.chat_id.clone().into());
    p.insert("original_content".into(), d.content.clone().into());
    p.insert("original_sender".into(), d.sender.clone().into());
    p.insert("original_timestamp".into(), rfc3339(d.timestamp).into());
    p.insert("was_from_me".into(), d.was_from_me.into());
    if !d.media_type.is_empty() {
        p.insert("original_media_type".into(), d.media_type.clone().into());
        p.insert("original_filename".into(), d.filename.clone().into());
    }
    envelope(MESSAGE_DELETED, device_id, p)
}
