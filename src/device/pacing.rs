//! Opt-in send pacing (GOWA `infrastructure/whatsapp/send_pacing.go`): a
//! daily allowance of sends and of new direct conversations per account, plus
//! a breaker that pauses the account after several refusals in a row.
//!
//! [`SendPacing::reserve`] admits a send right before dispatch and
//! [`Hold::finish`] settles it with what WhatsApp answered. Days are UTC;
//! stored rows are the count after a restart.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
};

use crate::{
    error::ApiError,
    storage::chat::{ChatStart, ChatStore},
    wa::{Jid, Server, sdk::prelude::Client},
};

/// Refusals in a row that pause the account.
pub const BREAKER_THRESHOLD: u32 = 5;
pub const BREAKER_COOLDOWN_MS: i64 = 15 * 60 * 1000;
const DAY_SECS: i64 = 86_400;
const DAY_MS: i64 = DAY_SECS * 1000;
const MINUTE_MS: i64 = 60_000;
/// Scheduled sends wait this long after a failed allowance read.
const READ_RETRY_SECS: u64 = 30;

/// `WHATSAPP_SEND_PACING_*`. Entry N applies N days after pairing; the last
/// entry repeats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Sends per UTC day, never empty.
    pub daily: Vec<usize>,
    /// New direct conversations per UTC day; empty means no cap.
    pub new_chats: Vec<usize>,
    /// Sends in any rolling 60-second window; 0 disables the minute cap.
    pub per_minute: usize,
}

/// GOWA `SendPacingLimit`; `None` for an empty list.
fn limit_for(limits: &[usize], age_days: i64) -> Option<usize> {
    let last = limits.len().checked_sub(1)?;
    Some(limits[usize::try_from(age_days).unwrap_or(0).min(last)])
}

/// Why a send was not admitted.
#[derive(Debug)]
pub enum Refusal {
    Limited {
        reason: String,
        retry_ms: i64,
    },
    /// The allowance could not be read; nothing was sent.
    Read(anyhow::Error),
}

impl From<anyhow::Error> for Refusal {
    fn from(error: anyhow::Error) -> Self {
        Self::Read(error)
    }
}

impl From<Refusal> for ApiError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Limited { reason, retry_ms } => {
                // Rounded up, so a client that waits this long is admitted.
                let secs = ((retry_ms + 999) / 1000).max(1) as u64;
                ApiError::new(
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    "SEND_PACING_LIMITED",
                    format!("Send pacing: {reason}. Retry in {secs} seconds."),
                )
                .with_results(serde_json::json!({ "retry_after": secs }))
                .retry_after(secs)
            }
            Refusal::Read(error) => ApiError::internal(error).retry_after(READ_RETRY_SECS),
        }
    }
}

/// What became of an admitted send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Acknowledged by WhatsApp, at this unix second.
    Accepted { id: String, at: i64 },
    /// Refused by WhatsApp: costs a send and counts toward the breaker.
    Refused { id: String },
    /// May have been delivered, so it keeps its place.
    Uncertain { id: Option<String> },
    /// Never left this process: gives its place back.
    Unsent,
}

/// PN/LID keys of a direct chat.
pub trait Aliases: Sync {
    /// `(key, alias)`: the phone JID and its LID when the pair is known,
    /// else the JID itself and an empty alias.
    fn keys(&self, jid: &Jid) -> impl Future<Output = anyhow::Result<(String, String)>> + Send;
}

impl Aliases for Client {
    async fn keys(&self, jid: &Jid) -> anyhow::Result<(String, String)> {
        let jid = jid.to_non_ad();
        Ok(match self.get_lid_pn_entry(&jid).await? {
            Some(entry) => (
                Jid::pn(&*entry.phone_number).to_string(),
                Jid::lid(&*entry.lid).to_string(),
            ),
            None => (jid.to_string(), String::new()),
        })
    }
}

/// One UTC day of an account.
#[derive(Default)]
struct Day {
    /// Days since the epoch.
    day: i64,
    /// Sends in flight.
    pending: usize,
    /// Uncertain deliveries without a message id.
    unknown: usize,
    /// Distinct outgoing ids, including rows deleted later.
    seen: HashSet<String>,
    revision: u64,
    loaded: bool,
    /// Earliest potential start per raw chat key, unix seconds.
    starts: HashMap<String, i64>,
    /// Reservations of new conversations without an outcome yet.
    open: HashMap<String, usize>,
}

impl Day {
    fn note_start(&mut self, key: &str, at: i64) {
        self.starts
            .entry(key.to_owned())
            .and_modify(|prior| *prior = at.min(*prior))
            .or_insert(at);
    }

    /// A place held by another sender may free up at once, so a job must not
    /// wait for tomorrow because of it.
    fn quota(&self, now: i64, pending: bool, limit: usize, unit: &str) -> Refusal {
        let left = (self.day + 1) * DAY_MS - now;
        Refusal::Limited {
            reason: format!("the daily allowance of {limit} {unit} is used up"),
            retry_ms: if pending { left.min(1000) } else { left },
        }
    }
}

#[derive(Default)]
struct State {
    day: Day,
    /// Completion timestamps (unix ms) for the rolling 60-second cap.
    recent: VecDeque<i64>,
    /// Changes when an in-flight conversation settles.
    settled: u64,
    /// Refusals in a row.
    refusals: u32,
    paused_until: i64,
}

impl State {
    fn start(&mut self, day: i64) {
        self.day = Day {
            day,
            ..Default::default()
        };
    }

    fn prune_recent(&mut self, now: i64) {
        let cutoff = now - MINUTE_MS;
        while self.recent.front().is_some_and(|&ts| ts <= cutoff) {
            self.recent.pop_front();
        }
    }

    fn limited(
        &mut self,
        now: i64,
        limit: usize,
        per_minute: usize,
        pinned: Option<&str>,
    ) -> Option<Refusal> {
        if now < self.paused_until {
            return Some(Refusal::Limited {
                reason: format!(
                    "WhatsApp refused {BREAKER_THRESHOLD} sends in a row, so this account is paused"
                ),
                retry_ms: self.paused_until - now,
            });
        }
        if pinned.is_some_and(|id| self.day.seen.contains(id)) {
            return None;
        }
        if per_minute > 0 {
            self.prune_recent(now);
            if self.recent.len() + self.day.pending >= per_minute {
                let retry_ms = if self.recent.len() >= per_minute {
                    let oldest_blocking = self.recent[self.recent.len() - per_minute];
                    (oldest_blocking + MINUTE_MS - now).max(1)
                } else {
                    1000
                };
                return Some(Refusal::Limited {
                    reason: format!("the per-minute allowance of {per_minute} sends is used up"),
                    retry_ms,
                });
            }
        }
        let charged = self.day.seen.len() + self.day.unknown;
        (charged + self.day.pending >= limit)
            .then(|| self.day.quota(now, charged < limit, limit, "sends"))
    }
}

#[derive(Default)]
struct Account {
    /// Admissions run one at a time. Settling never waits for it, so an ack
    /// can finish while history is being read.
    gate: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

impl Account {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("pacing state")
    }
}

/// The account a send is paced under.
pub struct Sender<'a, A> {
    pub chats: &'a ChatStore,
    /// Account JID.
    pub jid: &'a str,
    /// Unix seconds of the pairing that started its age.
    pub paired_at: i64,
    pub aliases: &'a A,
}

/// One allowance and breaker per account JID.
pub struct SendPacing {
    limits: Limits,
    accounts: Mutex<HashMap<String, Arc<Account>>>,
    /// Unix milliseconds.
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl SendPacing {
    pub fn new(limits: Limits) -> Self {
        Self::with_clock(limits, || chrono::Utc::now().timestamp_millis())
    }

    fn with_clock(limits: Limits, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self {
            limits,
            accounts: Mutex::default(),
            clock: Box::new(clock),
        }
    }

    fn account(&self, jid: &str) -> Arc<Account> {
        let mut accounts = self.accounts.lock().expect("pacing accounts");
        accounts.entry(jid.to_owned()).or_default().clone()
    }

    /// Admit one send to `recipient`. `pinned` is the message id of a retried
    /// send: an id already counted today costs nothing.
    pub async fn reserve<A: Aliases>(
        self: &Arc<Self>,
        sender: Sender<'_, A>,
        recipient: &Jid,
        pinned: Option<&str>,
    ) -> Result<Hold, Refusal> {
        let account = self.account(sender.jid);
        let _gate = account.gate.lock().await;
        loop {
            let revision = sender.chats.outgoing_revision(sender.jid);
            let day = (self.clock)().div_euclid(DAY_MS);
            let age = day - sender.paired_at.div_euclid(DAY_SECS);
            let limit = limit_for(&self.limits.daily, age).unwrap_or(usize::MAX);
            let (refresh, settled) = {
                let mut state = account.state();
                if state.day.day != day {
                    state.start(day);
                }
                let refresh = !state.day.loaded || state.day.revision != revision;
                // Storage may still know the pinned id.
                if let Some(refusal) =
                    state.limited((self.clock)(), limit, self.limits.per_minute, pinned)
                    && (!refresh || pinned.is_none())
                {
                    return Err(refusal);
                }
                (refresh, state.settled)
            };
            if refresh {
                self.restore(&account, &sender, day, revision).await?;
                continue;
            }
            let cap = limit_for(&self.limits.new_chats, age)
                .filter(|_| matches!(recipient.server, Server::Pn | Server::Lid));
            let start = match cap {
                Some(cap) => new_chat(&account, &sender, recipient, cap)
                    .await?
                    .map(|chat| (chat, cap)),
                None => None,
            };

            let mut state = account.state();
            let now = (self.clock)();
            // The day, a settled send or a phone message moved on meanwhile.
            if now.div_euclid(DAY_MS) != day
                || state.day.day != day
                || state.settled != settled
                || sender.chats.outgoing_revision(sender.jid) != revision
            {
                continue;
            }
            if let Some(refusal) = state.limited(now, limit, self.limits.per_minute, pinned) {
                return Err(refusal);
            }
            if let Some((chat, cap)) = &start {
                if chat.used + chat.held >= *cap {
                    return Err(state
                        .day
                        .quota(now, chat.used < *cap, *cap, "new conversations"));
                }
                *state.day.open.entry(chat.key.clone()).or_default() += 1;
            }
            let replay = pinned.is_some_and(|id| state.day.seen.contains(id));
            if !replay {
                state.day.pending += 1;
            }
            drop(state);
            return Ok(Hold {
                pacing: self.clone(),
                account: account.clone(),
                day,
                chat: start.map(|(chat, _)| chat.key),
                replay,
                id: pinned.map(str::to_owned),
                settled: false,
            });
        }
    }

    /// Read the day's rows once, then only after a phone message or history
    /// import.
    async fn restore<A>(
        &self,
        account: &Account,
        sender: &Sender<'_, A>,
        day: i64,
        revision: u64,
    ) -> anyhow::Result<()> {
        let since = day * DAY_SECS;
        let ids = sender.chats.sent_ids_since(sender.jid, since).await?;
        let starts = if self.limits.new_chats.is_empty() || ids.is_empty() {
            HashMap::new()
        } else {
            sender.chats.chat_starts_since(sender.jid, since).await?
        };
        let mut state = account.state();
        if state.day.day != day {
            return Ok(());
        }
        state.day.seen.extend(ids);
        for (key, at) in starts {
            state.day.note_start(&key, at);
        }
        state.day.revision = revision;
        state.day.loaded = true;
        Ok(())
    }
}

struct NewChat {
    key: String,
    /// Conversations confirmed as started today, and those still in flight.
    /// Both zero when this one fits without a closer look.
    used: usize,
    held: usize,
}

/// `None` when the send continues a conversation. Earlier starts are only
/// inspected when this one could exceed `cap`.
async fn new_chat<A: Aliases>(
    account: &Account,
    sender: &Sender<'_, A>,
    recipient: &Jid,
    cap: usize,
) -> anyhow::Result<Option<NewChat>> {
    let fits = |key: String| {
        Ok(Some(NewChat {
            key,
            used: 0,
            held: 0,
        }))
    };
    let (key, alias) = sender.aliases.keys(recipient).await?;
    if sender
        .chats
        .has_chat_history(sender.jid, &key, &alias)
        .await?
    {
        return Ok(None);
    }
    let candidates = {
        let state = account.state();
        let day = &state.day;
        // Already begun today: keep that key, so the ack of a retry can
        // correct an uncertain local time.
        for id in [&key, &alias] {
            if day.starts.contains_key(id) || day.open.contains_key(id) {
                return fits(id.clone());
            }
        }
        if day.starts.len() + day.open.len() < cap {
            return fits(key);
        }
        let mut candidates: HashMap<String, Option<i64>> =
            day.open.keys().map(|k| (k.clone(), None)).collect();
        candidates.extend(day.starts.iter().map(|(k, at)| (k.clone(), Some(*at))));
        candidates
    };
    // Aliases and earlier history can both arrive after a send.
    let mut unique: HashMap<String, (String, Option<i64>)> = HashMap::new();
    for (raw, at) in candidates {
        let jid: Jid = raw
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid chat {raw}: {e}"))?;
        let (phone, lid) = sender.aliases.keys(&jid).await?;
        let entry = unique.entry(phone).or_insert((lid, at));
        entry.1 = match (entry.1, at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    if unique.len() < cap {
        return fits(key);
    }
    let total = unique.len();
    let confirmed: Vec<ChatStart> = unique
        .into_iter()
        .filter_map(|(chat, (alias, at))| at.map(|at| ChatStart { chat, alias, at }))
        .collect();
    let used = sender
        .chats
        .count_chat_starts(sender.jid, &confirmed)
        .await?;
    Ok(Some(NewChat {
        key,
        used,
        held: total - confirmed.len(),
    }))
}

/// An admitted send. Dropped without [`Hold::finish`] (the request was
/// cancelled mid-send) it counts as an uncertain delivery.
pub struct Hold {
    pacing: Arc<SendPacing>,
    account: Arc<Account>,
    day: i64,
    /// Set when the send starts a new conversation.
    chat: Option<String>,
    replay: bool,
    id: Option<String>,
    settled: bool,
}

impl Hold {
    /// Remember the message id of a dispatched send, in case the hold is
    /// dropped while waiting for the ack.
    pub fn dispatched(&mut self, id: &str) {
        self.id = Some(id.to_owned());
    }

    pub fn finish(mut self, outcome: Outcome) {
        self.settle(outcome);
    }

    fn settle(&mut self, outcome: Outcome) {
        if std::mem::replace(&mut self.settled, true) {
            return;
        }
        let now = (self.pacing.clock)();
        let mut state = self.account.state();
        match &outcome {
            Outcome::Accepted { .. } => {
                state.refusals = 0;
                state.paused_until = 0;
            }
            Outcome::Refused { .. } => {
                state.refusals += 1;
                if state.refusals >= BREAKER_THRESHOLD {
                    state.refusals = 0;
                    state.paused_until = now + BREAKER_COOLDOWN_MS;
                }
            }
            Outcome::Uncertain { .. } | Outcome::Unsent => {}
        }
        // The first ack after midnight may precede the first reservation.
        // Charge the day of the stored row without releasing a newer hold.
        let ack_day = match &outcome {
            Outcome::Accepted { at, .. } => Some(at.div_euclid(DAY_SECS)),
            _ => None,
        };
        if let Some(day) = ack_day
            && day > state.day.day
            && day == now.div_euclid(DAY_MS)
        {
            state.start(day);
        }
        if state.day.day == self.day {
            if !self.replay {
                state.day.pending -= 1;
            }
            if let Some(chat) = &self.chat
                && let Some(open) = state.day.open.get_mut(chat)
            {
                *open -= 1;
                if *open == 0 {
                    state.day.open.remove(chat);
                }
            }
        } else if ack_day != Some(state.day.day) {
            return;
        }
        if self.chat.is_some() {
            state.settled += 1;
        }
        let (id, at) = match outcome {
            Outcome::Unsent => return,
            Outcome::Accepted { id, at } => (Some(id), at),
            Outcome::Refused { id } => (Some(id), now.div_euclid(1000)),
            Outcome::Uncertain { id } => (id, now.div_euclid(1000)),
        };
        if !self.replay {
            state.prune_recent(now);
            state.recent.push_back(now);
        }
        // A linked-device echo or a retry with this id costs nothing more.
        match id {
            Some(id) => {
                state.day.seen.insert(id);
            }
            None if !self.replay => state.day.unknown += 1,
            None => {}
        }
        if let Some(chat) = &self.chat {
            state.day.note_start(chat, at);
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let id = self.id.take();
        self.settle(Outcome::Uncertain { id });
    }
}

#[cfg(test)]
mod tests;
