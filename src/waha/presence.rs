//! Presence kept per session for `GET /api/{session}/presence[/{chatId}]` and
//! `presence.update` payloads (GOWS `presences` cache: per chat, one entry per
//! participant, kept for an hour).

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::ids;

const TTL: Duration = Duration::from_secs(60 * 60);

/// `WAHAPresenceStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Online,
    Offline,
    Typing,
    Recording,
    Paused,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
            Self::Typing => "typing",
            Self::Recording => "recording",
            Self::Paused => "paused",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "online" => Self::Online,
            "offline" => Self::Offline,
            "typing" => Self::Typing,
            "recording" => Self::Recording,
            "paused" => Self::Paused,
            _ => return None,
        })
    }

    /// Chat-scoped states need a `chatId`; online/offline are global.
    pub fn is_global(self) -> bool {
        matches!(self, Self::Online | Self::Offline)
    }
}

/// `WAHAPresenceData`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// `@c.us` / `@lid` id of who it is about.
    pub participant: String,
    pub kind: Kind,
    /// Seconds; only global presence carries it.
    pub last_seen: Option<i64>,
}

impl Entry {
    pub fn json(&self) -> Value {
        json!({
            "participant": self.participant,
            "lastKnownPresence": self.kind.as_str(),
            "lastSeen": self.last_seen,
        })
    }
}

/// `WAHAChatPresences` for one chat.
pub fn chat_json(chat: &str, entries: &[Entry]) -> Value {
    json!({
        "id": ids::to_cus(chat),
        "presences": entries.iter().map(Entry::json).collect::<Vec<_>>(),
    })
}

#[derive(Default)]
pub struct Cache {
    chats: Mutex<HashMap<String, (Instant, Vec<Entry>)>>,
}

impl Cache {
    /// Store `entry` for `chat`, replacing the participant's previous one.
    pub fn record(&self, chat: &str, entry: Entry) {
        let mut chats = self.chats.lock().expect("presence cache");
        let key = ids::to_cus(chat);
        let mut entries = match chats.remove(&key) {
            Some((at, entries)) if at.elapsed() < TTL => entries,
            _ => Vec::new(),
        };
        entries.retain(|e| e.participant != entry.participant);
        entries.push(entry);
        chats.insert(key, (Instant::now(), entries));
    }

    pub fn get(&self, chat: &str) -> Option<Vec<Entry>> {
        let chats = self.chats.lock().expect("presence cache");
        chats
            .get(&ids::to_cus(chat))
            .filter(|(at, _)| at.elapsed() < TTL)
            .map(|(_, entries)| entries.clone())
    }

    /// Every chat with live entries, sorted by id.
    pub fn all(&self) -> Vec<(String, Vec<Entry>)> {
        let mut chats = self.chats.lock().expect("presence cache");
        chats.retain(|_, (at, _)| at.elapsed() < TTL);
        let mut out: Vec<_> = chats
            .iter()
            .map(|(chat, (_, entries))| (chat.clone(), entries.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// GOWS "typing after a message" fix: a message from someone shown as
    /// typing/recording ends that; returns the paused entry to report.
    pub fn message_from(&self, chat: &str, sender: &str) -> Option<Entry> {
        let participant = ids::to_cus(sender);
        let composing = self.get(chat)?.into_iter().any(|e| {
            e.participant == participant && matches!(e.kind, Kind::Typing | Kind::Recording)
        });
        if !composing {
            return None;
        }
        let entry = Entry {
            participant,
            kind: Kind::Paused,
            last_seen: None,
        };
        self.record(chat, entry.clone());
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(p: &str, kind: Kind) -> Entry {
        Entry {
            participant: p.into(),
            kind,
            last_seen: None,
        }
    }

    #[test]
    fn keeps_one_entry_per_participant() {
        let cache = Cache::default();
        cache.record("1@g.us", entry("2@c.us", Kind::Typing));
        cache.record("1@g.us", entry("3@c.us", Kind::Typing));
        cache.record("1@g.us", entry("2@c.us", Kind::Paused));
        let got = cache.get("1@g.us").unwrap();
        assert_eq!(
            got,
            vec![entry("3@c.us", Kind::Typing), entry("2@c.us", Kind::Paused)]
        );
        assert_eq!(cache.all().len(), 1);
        assert!(cache.get("4@c.us").is_none());
    }

    #[test]
    fn message_ends_typing() {
        let cache = Cache::default();
        cache.record("5@s.whatsapp.net", entry("5@c.us", Kind::Typing));
        let paused = cache.message_from("5@s.whatsapp.net", "5:2@s.whatsapp.net");
        assert_eq!(paused, Some(entry("5@c.us", Kind::Paused)));
        assert_eq!(cache.message_from("5@c.us", "5@c.us"), None);
    }
}
