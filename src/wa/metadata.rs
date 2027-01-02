//! Attribution, media and album metadata of a message, as GOWA
//! `ExtractExternalAdReply`, `whatsapp_metadata.go` and `addAlbumAssociation`
//! report it. A key is present only when WhatsApp sent a value.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value};
use whatsapp_rust::protobuf::Enumeration;

use super::{message, proto as wa};

type Fields = Map<String, Value>;

/// Set `key` when there is a value, explicit zeroes included (GOWA
/// `putWebhookField`).
pub fn insert_some<T: Into<Value>>(v: &mut Fields, key: &str, value: Option<T>) {
    if let Some(value) = value {
        v.insert(key.into(), value.into());
    }
}

/// Set `key` when the string is not empty (GOWA `putNonEmptyString`).
pub fn insert_filled(v: &mut Fields, key: &str, value: &Option<String>) {
    insert_some(v, key, value.clone().filter(|s| !s.is_empty()));
}

/// Set `key` when the number is not zero (GOWA `putNonZeroUint32`).
pub fn insert_nonzero<T: Into<Value> + Default + PartialEq>(
    v: &mut Fields,
    key: &str,
    value: Option<T>,
) {
    insert_some(v, key, value.filter(|n| *n != T::default()));
}

fn insert_bytes(v: &mut Fields, key: &str, value: &Option<Vec<u8>>) {
    let bytes = value.as_deref().filter(|b| !b.is_empty());
    insert_some(v, key, bytes.map(|b| STANDARD.encode(b)));
}

fn insert_true(v: &mut Fields, key: &str, value: Option<bool>) {
    insert_some(v, key, value.filter(|b| *b));
}

fn non_empty(v: Fields) -> Option<Fields> {
    (!v.is_empty()).then_some(v)
}

/// The Meta ad a conversation started from.
pub fn referral(msg: &wa::Message) -> Option<Fields> {
    let ad = message::context_info(msg)?.external_ad_reply.as_option()?;
    let mut v = Fields::new();
    insert_filled(&mut v, "ctwa_clid", &ad.ctwa_clid);
    insert_filled(&mut v, "source_url", &ad.source_url);
    insert_filled(&mut v, "source_id", &ad.source_id);
    insert_filled(&mut v, "ref", &ad.r#ref);
    insert_filled(&mut v, "source_app", &ad.source_app);
    insert_filled(&mut v, "ad_title", &ad.title);
    insert_filled(&mut v, "ad_body", &ad.body);
    insert_filled(&mut v, "thumbnail_url", &ad.thumbnail_url);
    insert_filled(&mut v, "original_image_url", &ad.original_image_url);
    insert_filled(&mut v, "media_url", &ad.media_url);
    insert_filled(&mut v, "greeting_message_body", &ad.greeting_message_body);
    insert_filled(&mut v, "source_type", &ad.source_type);
    insert_some(&mut v, "media_type", ad.media_type.map(|t| t.proto_name()));
    insert_some(&mut v, "ad_type", ad.ad_type.map(|t| t.proto_name()));
    for (key, value) in [
        ("show_ad_attribution", ad.show_ad_attribution),
        ("contains_auto_reply", ad.contains_auto_reply),
        (
            "automated_greeting_message_shown",
            ad.automated_greeting_message_shown,
        ),
        ("click_to_whatsapp_call", ad.click_to_whatsapp_call),
    ] {
        insert_some(&mut v, key, value);
    }
    non_empty(v)
}

/// How the sender reached the chat.
pub fn conversion(ci: &wa::ContextInfo) -> Option<Fields> {
    let mut v = Fields::new();
    insert_filled(&mut v, "conversion_source", &ci.conversion_source);
    insert_bytes(&mut v, "conversion_data", &ci.conversion_data);
    insert_nonzero(
        &mut v,
        "conversion_delay_seconds",
        ci.conversion_delay_seconds,
    );
    insert_filled(
        &mut v,
        "entry_point_conversion_source",
        &ci.entry_point_conversion_source,
    );
    insert_filled(
        &mut v,
        "entry_point_conversion_app",
        &ci.entry_point_conversion_app,
    );
    insert_nonzero(
        &mut v,
        "entry_point_conversion_delay_seconds",
        ci.entry_point_conversion_delay_seconds,
    );
    insert_filled(
        &mut v,
        "entry_point_conversion_external_source",
        &ci.entry_point_conversion_external_source,
    );
    insert_filled(
        &mut v,
        "entry_point_conversion_external_medium",
        &ci.entry_point_conversion_external_medium,
    );
    non_empty(v)
}

/// Media details without URLs or keys (GOWA `ExtractMediaMetadata`).
pub fn media(msg: &wa::Message) -> Option<Fields> {
    let msg = message::unwrap(msg);
    let mut v = Fields::new();
    macro_rules! file {
        ($m:expr) => {
            insert_filled(&mut v, "mime_type", &$m.mimetype);
            insert_nonzero(&mut v, "file_length", $m.file_length);
            insert_bytes(&mut v, "file_sha256", &$m.file_sha256);
        };
    }
    macro_rules! size {
        ($m:expr) => {
            insert_nonzero(&mut v, "width", $m.width);
            insert_nonzero(&mut v, "height", $m.height);
        };
    }
    if let Some(m) = msg.image_message.as_option() {
        file!(m);
        size!(m);
    } else if let Some(m) = msg
        .video_message
        .as_option()
        .or(msg.ptv_message.as_option())
    {
        file!(m);
        size!(m);
        insert_nonzero(&mut v, "seconds", m.seconds);
        insert_true(&mut v, "gif_playback", m.gif_playback);
    } else if let Some(m) = msg.audio_message.as_option() {
        file!(m);
        insert_nonzero(&mut v, "seconds", m.seconds);
        insert_true(&mut v, "ptt", m.ptt);
    } else if let Some(m) = msg.document_message.as_option() {
        file!(m);
        insert_filled(&mut v, "file_name", &m.file_name);
    } else if let Some(m) = msg.sticker_message.as_option() {
        file!(m);
        size!(m);
        insert_true(&mut v, "is_animated", m.is_animated);
    }
    non_empty(v)
}

fn message_association(msg: &wa::Message) -> Option<&wa::MessageAssociation> {
    let sent = msg
        .device_sent_message
        .as_option()
        .and_then(|m| m.message.as_option());
    let child = msg
        .associated_child_message
        .as_option()
        .and_then(|m| m.message.as_option());
    let base = message::unwrap(msg);
    [Some(msg), sent, child, Some(base)]
        .into_iter()
        .flatten()
        .find_map(|m| {
            m.message_context_info
                .as_option()?
                .message_association
                .as_option()
        })
}

/// Linked message association `{ "type", "parent_id" }` (GOWA v10.12.0).
/// Omitted when WhatsApp sends no parent message ID.
pub fn association(msg: &wa::Message) -> Option<Fields> {
    let base = message::unwrap(msg);
    if base.album_message.is_set() {
        return None;
    }
    let assoc = message_association(msg)?;
    let parent_id = assoc
        .parent_message_key
        .as_option()?
        .id
        .as_deref()
        .filter(|id| !id.is_empty())?;
    let kind = assoc
        .association_type
        .map(|t| t.proto_name().to_ascii_lowercase())
        .unwrap_or_else(|| "unknown".into());
    let mut v = Fields::new();
    v.insert("type".into(), kind.into());
    v.insert("parent_id".into(), parent_id.into());
    Some(v)
}

/// The id of the album header an album item belongs to. The association sits
/// next to the wrappers, not inside them.
pub fn album_id(msg: &wa::Message) -> Option<String> {
    use wa::message_association::AssociationType;
    let base = message::unwrap(msg);
    if base.album_message.is_set() {
        return None;
    }
    let assoc = message_association(msg)?;
    if assoc.association_type != Some(AssociationType::MediaAlbum) {
        return None;
    }
    let id = assoc.parent_message_key.as_option()?.id.clone()?;
    (!id.is_empty()).then_some(id)
}
