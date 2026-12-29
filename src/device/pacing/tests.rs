//! Ported from GOWA `usecase/send_pacing_test.go` and
//! `infrastructure/whatsapp/send_pacing_test.go`. Only WhatsApp and the clock
//! are fake.

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use super::*;
use crate::storage::{Db, chat::Message};

const ME: &str = "628111@s.whatsapp.net";
const PHONE: &str = "628123@s.whatsapp.net";
const LID: &str = "111@lid";
/// 2026-12-19T00:00:00Z.
const DAY0: i64 = 1_797_638_400;
const HALF_DAY: i64 = DAY_SECS / 2;

/// Knows one contact under both keys, once `known` is set.
#[derive(Default)]
struct FakeAliases {
    known: Mutex<bool>,
}

impl Aliases for FakeAliases {
    async fn keys(&self, jid: &Jid) -> anyhow::Result<(String, String)> {
        let jid = jid.to_string();
        let known = *self.known.lock().unwrap();
        Ok(if known && (jid == PHONE || jid == LID) {
            (PHONE.into(), LID.into())
        } else {
            (jid, String::new())
        })
    }
}

struct Rig {
    pacing: Arc<SendPacing>,
    chats: ChatStore,
    aliases: FakeAliases,
    now: Arc<AtomicI64>,
    sends: AtomicUsize,
}

fn contact(n: usize) -> String {
    format!("62855500{n:04}@s.whatsapp.net")
}

impl Rig {
    /// Noon of the pairing day.
    fn new(daily: &[usize], new_chats: &[usize]) -> Self {
        let now = Arc::new(AtomicI64::new((DAY0 + HALF_DAY) * 1000));
        let mut rig = Self {
            pacing: Arc::new(SendPacing::new(Limits {
                daily: vec![],
                new_chats: vec![],
                per_minute: 0,
            })),
            chats: ChatStore::new(Db::open(":memory:").unwrap()),
            aliases: FakeAliases {
                known: Mutex::new(true),
            },
            now,
            sends: AtomicUsize::new(0),
        };
        rig.restart(daily, new_chats);
        rig
    }

    /// Drop everything a new process would not have.
    fn restart(&mut self, daily: &[usize], new_chats: &[usize]) {
        let clock = self.now.clone();
        self.pacing = Arc::new(SendPacing::with_clock(
            Limits {
                daily: daily.into(),
                new_chats: new_chats.into(),
                per_minute: 0,
            },
            move || clock.load(Ordering::SeqCst),
        ));
    }

    fn secs(&self) -> i64 {
        self.now.load(Ordering::SeqCst) / 1000
    }

    fn set(&self, secs: i64) {
        self.now.store(secs * 1000, Ordering::SeqCst);
    }

    async fn reserve(&self, to: &str, pinned: Option<&str>) -> Result<Hold, Refusal> {
        let sender = Sender {
            chats: &self.chats,
            jid: ME,
            paired_at: DAY0 + 3600,
            aliases: &self.aliases,
        };
        self.pacing
            .reserve(sender, &to.parse().unwrap(), pinned)
            .await
    }

    fn message(&self, id: &str, chat: &str, from_me: bool, at: i64) -> Message {
        Message {
            id: id.into(),
            chat_jid: chat.into(),
            device_id: ME.into(),
            sender: chat.into(),
            content: "hi".into(),
            timestamp: at,
            is_from_me: from_me,
            ..Default::default()
        }
    }

    /// A row the way a message event adds it, phone sends included.
    async fn stored(&self, id: &str, chat: &str, from_me: bool, at: i64) {
        let row = self.message(id, chat, from_me, at);
        self.chats.store_message(row).await.unwrap();
    }

    /// The whole API send: reserve, ack, store.
    async fn send(&self, to: &str) -> Result<(), Refusal> {
        let hold = self.reserve(to, None).await?;
        let id = format!("paced-{}", self.sends.fetch_add(1, Ordering::SeqCst) + 1);
        let at = self.secs();
        hold.finish(Outcome::Accepted { id: id.clone(), at });
        let row = self.message(&id, to, true, at);
        self.chats.store_sent_message(row).await.unwrap();
        Ok(())
    }

    #[track_caller]
    fn paced<T>(result: Result<T, Refusal>, retry_secs: i64, needle: &str) {
        match result {
            Err(Refusal::Limited { reason, retry_ms }) => {
                assert!(reason.contains(needle), "{reason}");
                assert_eq!(retry_ms, retry_secs * 1000, "{reason}");
            }
            Err(other) => panic!("not limited: {other:?}"),
            Ok(_) => panic!("send was admitted"),
        }
    }
}

const DAILY: &str = "daily allowance";
const NEW: &str = "new conversations";

#[test]
fn limits_saturate_at_the_last_entry() {
    let at = |age| limit_for(&[20, 40, 80], age).unwrap();
    assert_eq!([at(-1), at(1), at(2), at(400)], [20, 40, 80, 80]);
    assert_eq!(limit_for(&[], 0), None);
}

#[test]
fn a_refusal_is_a_429_with_retry_after() {
    use axum::response::IntoResponse;
    let error = ApiError::from(Refusal::Limited {
        reason: "the daily allowance of 20 sends is used up".into(),
        retry_ms: 3_599_001,
    });
    // The OpenAPI example of `SendLimited`.
    assert_eq!(error.code, "SEND_PACING_LIMITED");
    assert_eq!(
        error.message,
        "Send pacing: the daily allowance of 20 sends is used up. Retry in 3600 seconds."
    );
    assert_eq!(
        error.results,
        Some(serde_json::json!({ "retry_after": 3600 }))
    );
    let response = error.into_response();
    assert_eq!(response.status(), 429);
    assert_eq!(response.headers()["retry-after"], "3600");

    let read = ApiError::from(Refusal::Read(anyhow::anyhow!("database is locked")));
    assert_eq!(read.message, "database is locked");
    let response = read.into_response();
    assert_eq!(response.status(), 500);
    assert!(!response.headers().contains_key("retry-after"));
}

#[tokio::test]
async fn daily_allowance_follows_utc_days() {
    let limits = [2, 3];
    let mut rig = Rig::new(&limits, &[]);
    let to = contact(1);
    for (day, allowance) in [2, 3, 3].into_iter().enumerate() {
        for _ in 0..allowance {
            rig.send(&to).await.unwrap();
        }
        let midnight = DAY0 + (day as i64 + 1) * DAY_SECS;
        rig.set(midnight - 1);
        Rig::paced(rig.send(&to).await, 1, DAILY);
        // Stored rows are the count, so a restart does not hand it back.
        rig.restart(&limits, &[]);
        Rig::paced(rig.send(&to).await, 1, DAILY);
        rig.set(midnight);
    }
}

#[tokio::test]
async fn phone_messages_count_and_deleted_ones_stay_counted() {
    let rig = Rig::new(&[3], &[]);
    let to = contact(1);
    let now = rig.secs();
    rig.stored("yesterday", &to, true, now - DAY_SECS).await;
    rig.stored("received", &to, false, now).await;
    rig.stored("phone", &to, true, now).await;
    rig.send(&to).await.unwrap();
    rig.chats.delete_message(ME, &to, "phone").await.unwrap();
    rig.stored("phone-2", &to, true, now).await;
    Rig::paced(rig.send(&to).await, HALF_DAY, DAILY);
}

#[tokio::test]
async fn a_pinned_id_is_charged_once() {
    let rig = Rig::new(&[1], &[]);
    let to = contact(1);
    rig.stored("occurrence", &to, true, rig.secs()).await;
    for _ in 0..2 {
        let hold = rig.reserve(&to, Some("occurrence")).await.unwrap();
        hold.finish(Outcome::Accepted {
            id: "occurrence".into(),
            at: rig.secs(),
        });
        Rig::paced(rig.reserve(&to, Some("fresh")).await, HALF_DAY, DAILY);
    }
}

#[tokio::test]
async fn new_conversation_cap() {
    let mut rig = Rig::new(&[100], &[1, 2]);
    let (replied, first, second) = (contact(1), contact(2), contact(3));
    let yesterday = rig.secs() - DAY_SECS;
    rig.stored("incoming", &replied, false, yesterday).await;
    rig.stored("incoming-lid", LID, false, yesterday).await;
    // Replies never count, whichever key the history or the request uses.
    for to in [replied.as_str(), PHONE, LID] {
        rig.send(to).await.unwrap();
    }
    // Nor does a second message to the conversation just begun.
    rig.send(&first).await.unwrap();
    rig.send(&first).await.unwrap();
    Rig::paced(rig.send(&second).await, HALF_DAY, NEW);
    rig.send(&replied).await.unwrap();
    // Groups only use the daily allowance.
    rig.send("120363000000000042@g.us").await.unwrap();

    rig.restart(&[100], &[1, 2]);
    Rig::paced(rig.send(&second).await, HALF_DAY, NEW);

    rig.set(rig.secs() + DAY_SECS);
    rig.send(&second).await.unwrap();
    rig.send(&contact(4)).await.unwrap();
    Rig::paced(rig.send(&contact(5)).await, HALF_DAY, NEW);
}

#[tokio::test]
async fn aliases_learned_later_merge_conversations() {
    let rig = Rig::new(&[10], &[2]);
    *rig.aliases.known.lock().unwrap() = false;
    rig.stored("lid", LID, true, rig.secs()).await;
    rig.stored("phone", PHONE, true, rig.secs()).await;
    Rig::paced(rig.send(&contact(1)).await, HALF_DAY, NEW);
    *rig.aliases.known.lock().unwrap() = true;
    rig.send(&contact(1)).await.unwrap();
    Rig::paced(rig.send(&contact(2)).await, HALF_DAY, NEW);
}

#[tokio::test]
async fn open_holds_merge_when_the_mapping_appears() {
    let rig = Rig::new(&[10], &[2]);
    *rig.aliases.known.lock().unwrap() = false;
    let first = rig.reserve(LID, None).await.unwrap();
    *rig.aliases.known.lock().unwrap() = true;
    let second = rig.reserve(PHONE, None).await.unwrap();
    rig.send(&contact(1)).await.unwrap();
    first.finish(Outcome::Unsent);
    // Only waiting on another sender: look again soon.
    Rig::paced(rig.send(&contact(2)).await, 1, NEW);
    second.finish(Outcome::Unsent);
    rig.send(&contact(2)).await.unwrap();
}

#[tokio::test]
async fn earlier_history_turns_a_start_into_a_reply() {
    let rig = Rig::new(&[10], &[1]);
    rig.send(&contact(1)).await.unwrap();
    Rig::paced(rig.send(&contact(2)).await, HALF_DAY, NEW);
    let before = rig.secs() - 3600;
    rig.stored("incoming", &contact(1), false, before).await;
    rig.send(&contact(2)).await.unwrap();
    Rig::paced(rig.send(&contact(3)).await, HALF_DAY, NEW);
}

#[tokio::test]
async fn concurrent_sends_stay_within_both_caps() {
    let rig = Rig::new(&[5], &[2]);
    let known = contact(0);
    rig.stored("incoming", &known, false, rig.secs() - DAY_SECS)
        .await;
    let targets: Vec<String> = (1..=20).map(contact).collect();
    let results =
        futures_util::future::join_all(targets.iter().map(|to| rig.reserve(to, None))).await;
    let mut holds: Vec<Hold> = results.into_iter().flatten().collect();
    assert_eq!(holds.len(), 2);
    // Replies may use the rest of the daily allowance, and no more.
    let replies = futures_util::future::join_all((0..20).map(|_| rig.reserve(&known, None))).await;
    holds.extend(replies.into_iter().flatten());
    assert_eq!(holds.len(), 5);
    Rig::paced(rig.reserve(&known, None).await, 1, DAILY);
}

#[tokio::test]
async fn only_an_unsent_send_gives_its_place_back() {
    let rig = Rig::new(&[1], &[1]);
    let to = contact(1);
    rig.reserve(&to, None)
        .await
        .unwrap()
        .finish(Outcome::Unsent);
    // A cancelled request drops its hold: it may have been delivered.
    drop(rig.reserve(&to, None).await.unwrap());
    Rig::paced(rig.send(&to).await, HALF_DAY, DAILY);

    let rig = Rig::new(&[100], &[1]);
    let mut hold = rig.reserve(&to, None).await.unwrap();
    hold.dispatched("lost");
    drop(hold);
    Rig::paced(rig.send(&contact(2)).await, HALF_DAY, NEW);
    rig.send(&to).await.unwrap();
}

#[tokio::test]
async fn breaker_pauses_after_refusals_in_a_row() {
    let rig = Rig::new(&[1000], &[]);
    let to = contact(1);
    let settle = |outcome: Outcome, times: u32| {
        let (rig, to) = (&rig, &to);
        async move {
            for _ in 0..times {
                let hold = rig.reserve(to, None).await.unwrap();
                hold.finish(outcome.clone());
            }
        }
    };
    let refused = Outcome::Refused { id: "x".into() };
    // Connection trouble says nothing about the account.
    settle(Outcome::Uncertain { id: None }, BREAKER_THRESHOLD).await;
    settle(Outcome::Unsent, BREAKER_THRESHOLD).await;
    // A success in between starts the count again.
    settle(refused.clone(), BREAKER_THRESHOLD - 1).await;
    rig.send(&to).await.unwrap();
    let waiting = rig.reserve(&to, None).await.unwrap();
    settle(refused.clone(), BREAKER_THRESHOLD).await;
    let cooldown = BREAKER_COOLDOWN_MS / 1000;
    Rig::paced(rig.send(&to).await, cooldown, "paused");
    rig.set(rig.secs() + cooldown - 1);
    Rig::paced(rig.send(&to).await, 1, "paused");
    rig.set(rig.secs() + 1);
    rig.send(&to).await.unwrap();

    // The late ack of an earlier send reopens a paused account.
    settle(refused, BREAKER_THRESHOLD).await;
    Rig::paced(rig.send(&to).await, cooldown, "paused");
    waiting.finish(Outcome::Accepted {
        id: "late".into(),
        at: rig.secs(),
    });
    rig.send(&to).await.unwrap();
}

#[tokio::test]
async fn an_ack_across_midnight_is_charged_to_the_new_day() {
    for ack_first in [false, true] {
        let rig = Rig::new(&[2], &[1]);
        let known = contact(1);
        rig.stored("incoming", &known, false, rig.secs() - DAY_SECS)
            .await;
        let hold = rig.reserve(&contact(2), None).await.unwrap();
        rig.set(DAY0 + DAY_SECS);
        if !ack_first {
            rig.send(&known).await.unwrap();
        }
        hold.finish(Outcome::Accepted {
            id: "late-ack".into(),
            at: rig.secs(),
        });
        if ack_first {
            Rig::paced(rig.send(&contact(3)).await, DAY_SECS, NEW);
            rig.send(&known).await.unwrap();
        }
        Rig::paced(rig.send(&known).await, DAY_SECS, DAILY);
    }
}

#[tokio::test]
async fn per_minute_cap_rolls_over_sixty_seconds() {
    let mut rig = Rig::new(&[100], &[]);
    let clock = rig.now.clone();
    rig.pacing = Arc::new(SendPacing::with_clock(
        Limits {
            daily: vec![100],
            new_chats: vec![],
            per_minute: 2,
        },
        move || clock.load(Ordering::SeqCst),
    ));
    let to = contact(1);

    // Unsent releases its per-minute slot immediately.
    let h0 = rig.reserve(&to, None).await.unwrap();
    h0.finish(Outcome::Unsent);

    // Two completed sends fill the 60-second window.
    rig.send(&to).await.unwrap();
    rig.set(rig.secs() + 10);
    rig.send(&to).await.unwrap();

    // Third send within 60s is refused with 50s remaining until the first rolls off.
    Rig::paced(rig.send(&to).await, 50, "per-minute");

    // After the first send is > 60s old, one slot reopens.
    rig.set(rig.secs() + 50);
    rig.send(&to).await.unwrap();
    Rig::paced(rig.send(&to).await, 10, "per-minute");
}
