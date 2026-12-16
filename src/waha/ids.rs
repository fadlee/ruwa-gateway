//! WAHA identifiers: chat ids in `@c.us` form and serialized message ids
//! (`{fromMe}_{chatId}_{id}[_{participant}]`). Ports of WAHA
//! `core/utils/jids.ts`, `core/utils/ids.ts` and the GOWS `buildMessageId`.

fn is_group(jid: &str) -> bool {
    jid.ends_with("@g.us")
}

fn is_broadcast(jid: &str) -> bool {
    jid.ends_with("@broadcast")
}

fn is_newsletter(jid: &str) -> bool {
    jid.ends_with("@newsletter")
}

fn is_lid(jid: &str) -> bool {
    jid.ends_with("@lid") || jid.ends_with("@hosted.lid")
}

fn is_meta_ai(jid: &str) -> bool {
    jid.ends_with("@meta.ai")
}

/// Drop the `:device` part (`123:4@lid` → `123@lid`); hosted (Cloud API)
/// devices map to their user server (`@hosted.lid` → `@lid`).
fn normalize(jid: &str) -> String {
    match jid.split_once('@') {
        Some((user, server)) => {
            let user = user.split(':').next().unwrap_or(user);
            let server = if server == "hosted.lid" {
                "lid"
            } else {
                server
            };
            format!("{user}@{server}")
        }
        None => jid.to_owned(),
    }
}

/// WAHA `toCusFormat`: `111@s.whatsapp.net` → `111@c.us`; groups, broadcast,
/// newsletters keep their form, LIDs lose the device part. Empty stays empty.
pub fn to_cus(jid: &str) -> String {
    if jid.is_empty() || is_group(jid) || is_broadcast(jid) || is_newsletter(jid) || jid == "me" {
        return jid.to_owned();
    }
    if is_lid(jid) {
        return normalize(jid);
    }
    let user = jid.split('@').next().unwrap_or(jid);
    let user = user.split(':').next().unwrap_or(user);
    format!("{user}@c.us")
}

/// [`to_cus`] for an optional value, `None` for empty.
pub fn to_cus_opt(jid: Option<&str>) -> Option<String> {
    jid.filter(|j| !j.is_empty()).map(to_cus)
}

/// WAHA `toJID`: `111@c.us` (or a bare number) → `111@s.whatsapp.net`;
/// groups, broadcast, newsletters, LIDs and Meta AI are kept.
pub fn to_jid(chat_id: &str) -> String {
    if is_group(chat_id)
        || is_broadcast(chat_id)
        || is_newsletter(chat_id)
        || is_lid(chat_id)
        || is_meta_ai(chat_id)
    {
        return chat_id.to_owned();
    }
    let user = chat_id.split('@').next().unwrap_or(chat_id);
    format!("{user}@s.whatsapp.net")
}

/// A parsed serialized message id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageKey {
    /// `None` when only a bare id was given (soft parsing).
    pub from_me: Option<bool>,
    /// Chat in engine form (`@s.whatsapp.net`, `@g.us`, `@lid`, ...).
    pub remote_jid: Option<String>,
    pub id: String,
    pub participant: Option<String>,
}

pub const MESSAGE_ID_FORMAT_ERROR: &str =
    "Message id be in format false_11111111111@c.us_AAAAAAAAAAAAAAAAAAAA[_participant]";

/// WAHA `parseMessageIdSerialized`. With `soft`, a value that is not a
/// serialized id is taken as a bare message id.
pub fn parse_message_id(message_id: &str, soft: bool) -> Result<MessageKey, &'static str> {
    let mut parts: Vec<&str> = message_id.split('_').collect();
    let (from_me, chat_id) = match parts.len() {
        0 | 1 => ("", ""),
        _ => (parts[0], parts[1]),
    };
    let mut rest: Vec<&str> = if parts.len() > 2 {
        parts.split_off(2)
    } else {
        Vec::new()
    };
    let mut participant = None;
    if rest.len() > 1 && rest.last().is_some_and(|p| p.contains('@')) {
        participant = rest.pop().map(str::to_owned);
    }
    let id = rest.join("_");
    let valid = matches!(from_me, "true" | "false") && !chat_id.is_empty() && !id.is_empty();
    if !valid {
        if soft {
            return Ok(MessageKey {
                from_me: None,
                remote_jid: None,
                id: message_id.to_owned(),
                participant: None,
            });
        }
        return Err(MESSAGE_ID_FORMAT_ERROR);
    }
    Ok(MessageKey {
        from_me: Some(from_me == "true"),
        remote_jid: Some(to_jid(chat_id)),
        id,
        participant: participant.map(|p| to_jid(&p)),
    })
}

/// The bare WhatsApp id inside a serialized (or bare) id; `None` for empty
/// (GOWS `getMessageIdFromSerialized`).
pub fn bare_message_id(serialized: Option<&str>) -> Option<String> {
    let serialized = serialized.filter(|s| !s.is_empty())?;
    parse_message_id(serialized, true).ok().map(|k| k.id)
}

/// GOWS `buildMessageId`: `{fromMe}_{chat}_{id}`, plus `_{sender}` in groups
/// and broadcasts.
pub fn build_message_id(
    chat: &str,
    id: &str,
    from_me: bool,
    is_group: bool,
    sender: &str,
) -> String {
    let chat = to_cus(chat);
    if is_group {
        format!("{from_me}_{chat}_{id}_{}", to_cus(sender))
    } else {
        format!("{from_me}_{chat}_{id}")
    }
}

/// Whether a chat's messages carry the sender in their id (GOWS `IsGroup`
/// for sends: groups and broadcasts).
pub fn has_participant(chat: &str) -> bool {
    is_group(chat) || is_broadcast(chat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cus_format() {
        assert_eq!(to_cus("111@s.whatsapp.net"), "111@c.us");
        assert_eq!(to_cus("111:12@s.whatsapp.net"), "111@c.us");
        assert_eq!(to_cus("179:99@hosted.lid"), "179@lid");
        assert_eq!(to_cus("179:3@lid"), "179@lid");
        assert_eq!(to_cus("111@c.us"), "111@c.us");
        assert_eq!(to_cus("222:3@lid"), "222@lid");
        assert_eq!(to_cus("123-456@g.us"), "123-456@g.us");
        assert_eq!(to_cus("status@broadcast"), "status@broadcast");
        assert_eq!(to_cus("1@newsletter"), "1@newsletter");
        assert_eq!(to_cus(""), "");
        assert_eq!(to_cus_opt(Some("")), None);
    }

    #[test]
    fn jid_format() {
        assert_eq!(to_jid("111@c.us"), "111@s.whatsapp.net");
        assert_eq!(to_jid("111"), "111@s.whatsapp.net");
        assert_eq!(to_jid("111@s.whatsapp.net"), "111@s.whatsapp.net");
        assert_eq!(to_jid("222@lid"), "222@lid");
        assert_eq!(to_jid("1-2@g.us"), "1-2@g.us");
        assert_eq!(to_jid("status@broadcast"), "status@broadcast");
    }

    #[test]
    fn parses_serialized_ids() {
        // Examples from WAHA `parseMessageIdSerialized`.
        let k = parse_message_id("false_11111111111@c.us_AAA", false).unwrap();
        assert_eq!(k.from_me, Some(false));
        assert_eq!(k.remote_jid.as_deref(), Some("11111111111@s.whatsapp.net"));
        assert_eq!(k.id, "AAA");
        assert_eq!(k.participant, None);

        let k = parse_message_id("true_123@g.us_AAA_111@lid", false).unwrap();
        assert_eq!(k.from_me, Some(true));
        assert_eq!(k.remote_jid.as_deref(), Some("123@g.us"));
        assert_eq!(k.id, "AAA");
        assert_eq!(k.participant.as_deref(), Some("111@lid"));

        let k = parse_message_id("false_status@broadcast_AAA__part__abc_111@lid", false).unwrap();
        assert_eq!(k.id, "AAA__part__abc");
        assert_eq!(k.participant.as_deref(), Some("111@lid"));

        let k = parse_message_id("AAA", true).unwrap();
        assert_eq!(k.id, "AAA");
        assert_eq!(k.from_me, None);
        assert_eq!(parse_message_id("AAA", false), Err(MESSAGE_ID_FORMAT_ERROR));

        assert_eq!(
            bare_message_id(Some("true_1@c.us_XYZ")).as_deref(),
            Some("XYZ")
        );
        assert_eq!(bare_message_id(Some("XYZ")).as_deref(), Some("XYZ"));
        assert_eq!(bare_message_id(Some("")), None);
        assert_eq!(bare_message_id(None), None);
    }

    #[test]
    fn builds_ids_like_gows() {
        assert_eq!(
            build_message_id(
                "111@s.whatsapp.net",
                "AAA",
                false,
                false,
                "111@s.whatsapp.net"
            ),
            "false_111@c.us_AAA"
        );
        assert_eq!(
            build_message_id("1-2@g.us", "AAA", true, true, "999:4@s.whatsapp.net"),
            "true_1-2@g.us_AAA_999@c.us"
        );
    }
}
