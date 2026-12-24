//! Second copies of a message already handled.
//!
//! A message we could not decrypt is asked for twice: from its sender (a retry
//! receipt) and from our own phone. Both may answer, with one id and the same
//! content but different metadata (`deviceListMetadata`, thumbnails), so the
//! SDK's byte-exact guard lets both through. GOWA only asks the sender, and
//! forwards such a message once.

use std::{
    collections::{HashSet, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use crate::{
    events::{IncomingMessage, Resolver, normalize},
    wa::{Server, message as msgx},
};

/// Copies seen hours apart still count: a sender answers once it is online.
const MAX_ENTRIES: usize = 10_000;

/// The latest messages handled by one device, oldest dropped first.
#[derive(Default)]
pub(crate) struct Handled {
    keys: HashSet<u64>,
    order: VecDeque<u64>,
}

impl Handled {
    /// Whether `key` is new (and remember it).
    fn insert(&mut self, key: u64) -> bool {
        if !self.keys.insert(key) {
            return false;
        }
        self.order.push_back(key);
        if self.order.len() > MAX_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.keys.remove(&oldest);
        }
        true
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.order.clear();
    }
}

/// What makes two copies the same message. `None` when that cannot be told:
/// the message is then always forwarded.
async fn key<R: Resolver>(r: &R, m: &IncomingMessage) -> Option<u64> {
    // A channel edit reuses the id of the post, and channels are not encrypted.
    if m.id.is_empty() || m.chat.server == Server::Newsletter {
        return None;
    }
    let msg = &*m.message;
    let (kind, content) = if let Some(id) = msgx::revoked_id(msg) {
        ("revoke", id.to_owned())
    } else if let Some((id, edited)) = msgx::edit(msg) {
        ("edit", format!("{id} {}", msgx::storage_text(edited)))
    } else if let Some((reacted, emoji)) = msgx::reaction(msg) {
        let id = reacted.id.as_deref().unwrap_or_default();
        ("reaction", format!("{id} {emoji}"))
    } else {
        ("message", msgx::storage_text(msg))
    };
    let media = msgx::media_info(msg).map(|i| (i.media_type, i.file_sha256));
    if content.is_empty() && media.is_none() {
        return None;
    }
    // One copy may name a person by LID and the other by phone number.
    let chat = normalize(r, &m.chat.to_non_ad()).await.to_string();
    let sender = normalize(r, &m.sender).await.to_non_ad().to_string();
    let mut hasher = DefaultHasher::new();
    (&m.id, chat, sender, kind, content, media).hash(&mut hasher);
    Some(hasher.finish())
}

/// Whether this message was handled before (and remember it).
pub(super) async fn is_repeat<R: Resolver>(
    handled: &std::sync::Mutex<Handled>,
    r: &R,
    m: &IncomingMessage,
) -> bool {
    match key(r, m).await {
        Some(key) => !handled.lock().expect("handled messages lock").insert(key),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{
        events::MediaRef,
        wa::{Jid, jid::parse_jid, proto, sdk::protobuf::MessageField},
    };

    struct Names;

    impl Resolver for Names {
        async fn pn_for_lid(&self, lid: &Jid) -> Option<Jid> {
            (lid.user == "77").then(|| Jid::pn("628111"))
        }
        async fn display_name(&self, _: &Jid, _: bool, _: &str) -> String {
            String::new()
        }
        fn auto_download(&self) -> bool {
            false
        }
        async fn save_media<'a>(&'a self, _: MediaRef<'a>) -> anyhow::Result<String> {
            unreachable!()
        }
    }

    const GROUP: &str = "1203@g.us";

    fn message(id: &str, chat: &str, sender: &str, message: proto::Message) -> IncomingMessage {
        IncomingMessage {
            id: id.into(),
            chat: parse_jid(chat).unwrap(),
            sender: parse_jid(sender).unwrap(),
            is_from_me: false,
            push_name: String::new(),
            timestamp: 100,
            verified_name: None,
            verified_level: None,
            is_business: false,
            sender_alt: None,
            admin_revoke: false,
            message: Arc::new(message),
        }
    }

    fn image(sha: &[u8], thumbnail: Option<&[u8]>) -> proto::Message {
        let mut image = proto::message::ImageMessage::default();
        image.file_sha256 = Some(sha.to_vec());
        image.jpeg_thumbnail = thumbnail.map(<[u8]>::to_vec);
        let mut msg = proto::Message::default();
        msg.image_message = MessageField::some(image);
        msg
    }

    /// Feed the messages in order; which ones are repeats?
    async fn repeats(messages: &[IncomingMessage]) -> Vec<bool> {
        let handled = Mutex::new(Handled::default());
        let mut out = Vec::new();
        for m in messages {
            out.push(is_repeat(&handled, &Names, m).await);
        }
        out
    }

    #[tokio::test]
    async fn copies_that_differ_in_metadata_are_repeats() {
        // As seen live: another timestamp and device-list metadata, and plain
        // text in either text field.
        let first = message("A", GROUP, "77@lid", msgx::conversation("halo"));
        let mut text = msgx::extended_text("halo", Default::default());
        let mut info = proto::MessageContextInfo::default();
        info.device_list_metadata_version = Some(2);
        text.message_context_info = MessageField::some(info);
        let mut second = message("A", GROUP, "77:3@lid", text);
        second.timestamp = 7;
        second.is_business = true;
        assert_eq!(repeats(&[first, second]).await, [false, true]);

        let first = message("B", GROUP, "77@lid", image(b"sha", Some(b"thumb")));
        let second = message("B", GROUP, "77@lid", image(b"sha", None));
        assert_eq!(repeats(&[first, second]).await, [false, true]);
    }

    #[tokio::test]
    async fn lid_and_phone_number_name_the_same_chat() {
        let first = message("A", "77@lid", "77@lid", msgx::conversation("halo"));
        let pn = "628111@s.whatsapp.net";
        let second = message("A", pn, pn, msgx::conversation("halo"));
        assert_eq!(repeats(&[first, second]).await, [false, true]);
    }

    #[tokio::test]
    async fn different_messages_are_kept() {
        let base = || message("A", GROUP, "77@lid", msgx::conversation("halo"));
        let other_id = message("B", GROUP, "77@lid", msgx::conversation("halo"));
        let other_sender = message("A", GROUP, "78@lid", msgx::conversation("halo"));
        let other_chat = message("A", "1204@g.us", "77@lid", msgx::conversation("halo"));
        let other_text = message("A", GROUP, "77@lid", msgx::conversation("hai"));
        let media = message("A", GROUP, "77@lid", image(b"one", None));
        let other_media = message("A", GROUP, "77@lid", image(b"two", None));
        let all = [
            base(),
            other_id,
            other_sender,
            other_chat,
            other_text,
            media,
            other_media,
        ];
        assert_eq!(repeats(&all).await, [false; 7]);
    }

    #[tokio::test]
    async fn channel_edits_and_unreadable_messages_are_kept() {
        let post = |text: &str| {
            let channel = "1203@newsletter";
            message("A", channel, channel, msgx::conversation(text))
        };
        assert_eq!(repeats(&[post("a"), post("a")]).await, [false, false]);
        let empty = || message("B", GROUP, "77@lid", proto::Message::default());
        let readable = message("B", GROUP, "77@lid", msgx::conversation("halo"));
        assert_eq!(
            repeats(&[empty(), empty(), readable]).await,
            [false, false, false]
        );
    }

    #[test]
    fn the_oldest_is_forgotten_first() {
        let mut handled = Handled::default();
        for key in 0..=MAX_ENTRIES as u64 {
            assert!(handled.insert(key));
        }
        assert_eq!(handled.keys.len(), MAX_ENTRIES);
        assert!(!handled.insert(1));
        assert!(handled.insert(0));
    }
}
