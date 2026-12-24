//! Blast queue (GOWA `sqlite_repository_blast*.go`): one row per Blast with
//! its counters, one per recipient, and the next allowed attempt per account.
//!
//! All calls share one connection, so a transaction sees no other writer.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use diesel::{
    prelude::*,
    result::Error as DbError,
    sql_query,
    sql_types::{BigInt, Integer, Text},
};

use super::Db;

diesel::table! {
    blasts (id) {
        id -> Text,
        device_id -> Text,
        account -> Text,
        name -> Text,
        message_type -> Text,
        asset_json -> Text,
        request_hash -> Text,
        interval_seconds -> Integer,
        scheduled_at -> BigInt,
        created_at -> BigInt,
        updated_at -> BigInt,
        status -> Text,
        last_error -> Text,
        pending -> Integer,
        sending -> Integer,
        sent -> Integer,
        failed -> Integer,
        unknown -> Integer,
        cancelled -> Integer,
    }
}

diesel::table! {
    blast_recipients (blast_id, row_num) {
        blast_id -> Text,
        row_num -> Integer,
        phone -> Text,
        message -> Text,
        status -> Text,
        message_id -> Text,
        last_error -> Text,
        sent_at -> Nullable<BigInt>,
        resolved_jid -> Nullable<Text>,
    }
}

diesel::table! {
    blast_cooldowns (account) {
        account -> Text,
        next_at -> BigInt,
    }
}

pub const QUEUED: &str = "queued";
pub const RUNNING: &str = "running";
pub const PAUSED: &str = "paused";
pub const COMPLETED: &str = "completed";
pub const CANCELLED: &str = "cancelled";

pub const PENDING: &str = "pending";
pub const SENDING: &str = "sending";
pub const SENT: &str = "sent";
pub const FAILED: &str = "failed";
pub const UNKNOWN: &str = "unknown";

/// A Blast belongs to one slot; `account` binds it to the original sender.
/// Times are unix milliseconds.
#[derive(Debug, Clone, PartialEq, Queryable, Selectable, Insertable)]
#[diesel(table_name = blasts)]
pub struct Blast {
    pub id: String,
    pub device_id: String,
    pub account: String,
    pub name: String,
    pub message_type: String,
    /// `{path, filename, content_type}` of the shared attachment, or empty.
    pub asset_json: String,
    /// Fingerprint of the request, set when it carried an Idempotency-Key.
    pub request_hash: String,
    pub interval_seconds: i32,
    pub scheduled_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub status: String,
    pub last_error: String,
    pub pending: i32,
    pub sending: i32,
    pub sent: i32,
    pub failed: i32,
    pub unknown: i32,
    pub cancelled: i32,
}

impl Blast {
    pub fn total(&self) -> i32 {
        self.pending + self.sending + self.sent + self.failed + self.unknown + self.cancelled
    }
}

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = blast_recipients)]
pub struct Recipient {
    /// Physical CSV line.
    pub row_num: i32,
    pub phone: String,
    pub message: String,
    pub status: String,
    pub message_id: String,
    pub last_error: String,
    pub sent_at: Option<i64>,
}

/// A rendered row of a new Blast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRecipient {
    pub row: i32,
    pub phone: String,
    pub message: String,
}

/// A Blast the worker may try to claim.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Due {
    #[diesel(sql_type = Text)]
    pub id: String,
    #[diesel(sql_type = Text)]
    pub device_id: String,
    #[diesel(sql_type = Text)]
    pub account: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Pause,
    Resume,
    Cancel,
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finish {
    Sent,
    Failed(String),
    /// May have been delivered. Never retried.
    Unknown(String),
    /// Error 463: fails the row and pauses every Blast of the account.
    Restricted(String),
}

/// Which Blasts may send now. A started Blast keeps its slot across pause
/// and resume, so a paused one at the head blocks the next in the same slot.
/// Keep the ordering aligned with `idx_blasts_queue`.
const ELIGIBLE: &str = "b.status IN ('queued','running') AND b.pending > 0 AND b.scheduled_at <= ?1
    AND b.id = (SELECT head.id FROM blasts head
        WHERE head.device_id = b.device_id AND head.status IN ('queued','running','paused')
        ORDER BY (head.sending + head.sent + head.failed + head.unknown > 0) DESC,
            head.scheduled_at, head.created_at, head.id LIMIT 1)
    AND NOT EXISTS (SELECT 1 FROM blasts busy WHERE busy.account = b.account AND busy.sending = 1)
    AND NOT EXISTS (SELECT 1 FROM blast_cooldowns recent
        WHERE recent.account = b.account AND recent.next_at > ?1)";

#[derive(Clone)]
pub struct BlastStore {
    db: Db,
    /// Accounts WhatsApp restricted whose pause is not stored yet. Claims
    /// check it, so a failed write cannot let another message out.
    blocked: Arc<Mutex<HashMap<String, String>>>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn extend_cooldown(conn: &mut SqliteConnection, account: &str, until: i64) -> QueryResult<()> {
    sql_query(
        "INSERT INTO blast_cooldowns (account, next_at) VALUES (?1, ?2)
         ON CONFLICT (account) DO UPDATE SET next_at = excluded.next_at
         WHERE excluded.next_at > blast_cooldowns.next_at",
    )
    .bind::<Text, _>(account)
    .bind::<BigInt, _>(until)
    .execute(conn)
    .map(|_| ())
}

fn pause_blasts(
    conn: &mut SqliteConnection,
    account: &str,
    reason: &str,
    now: i64,
) -> QueryResult<()> {
    diesel::update(
        blasts::table
            .filter(blasts::account.eq(account))
            .filter(blasts::status.eq_any([QUEUED, RUNNING])),
    )
    .set((
        blasts::status.eq(PAUSED),
        blasts::last_error.eq(reason),
        blasts::updated_at.eq(now),
    ))
    .execute(conn)
    .map(|_| ())
}

/// Settle the Blast of a finished row and start the account's interval.
fn finish_attempt(
    conn: &mut SqliteConnection,
    id: &str,
    status: &str,
    reason: &str,
    restricted: bool,
    now: i64,
) -> QueryResult<()> {
    let (interval, account): (i32, String) = blasts::table
        .filter(blasts::id.eq(id))
        .filter(blasts::sending.eq(1))
        .select((blasts::interval_seconds, blasts::account))
        .first(conn)?;
    if restricted {
        pause_blasts(conn, &account, reason, now)?;
    }
    // Also after the last row, so the next Blast respects this interval.
    extend_cooldown(conn, &account, now + i64::from(interval) * 1000)?;
    sql_query(
        "UPDATE blasts SET sending = 0,
            sent = sent + (?1 = 'sent'),
            failed = failed + (?1 = 'failed'),
            unknown = unknown + (?1 = 'unknown'),
            status = CASE WHEN pending = 0 AND status <> 'cancelled' THEN 'completed' ELSE status END,
            last_error = CASE WHEN ?2 <> '' AND (status <> 'paused' OR last_error = '') THEN ?2 ELSE last_error END,
            updated_at = ?3
         WHERE id = ?4",
    )
    .bind::<Text, _>(status)
    .bind::<Text, _>(reason)
    .bind::<BigInt, _>(now)
    .bind::<Text, _>(id)
    .execute(conn)
    .map(|_| ())
}

impl BlastStore {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            blocked: Arc::default(),
        }
    }

    pub async fn create(&self, blast: Blast, rows: Vec<NewRecipient>) -> anyhow::Result<()> {
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    diesel::insert_into(blasts::table)
                        .values(&blast)
                        .execute(conn)?;
                    for chunk in rows.chunks(500) {
                        let values: Vec<_> = chunk
                            .iter()
                            .map(|row| {
                                (
                                    blast_recipients::blast_id.eq(&blast.id),
                                    blast_recipients::row_num.eq(row.row),
                                    blast_recipients::phone.eq(&row.phone),
                                    blast_recipients::message.eq(&row.message),
                                )
                            })
                            .collect();
                        diesel::insert_into(blast_recipients::table)
                            .values(&values)
                            .execute(conn)?;
                    }
                    Ok(())
                })
            })
            .await
    }

    pub async fn get(&self, device_id: &str, id: &str) -> anyhow::Result<Option<Blast>> {
        let (device_id, id) = (device_id.to_owned(), id.to_owned());
        self.db
            .run(move |conn| {
                blasts::table
                    .filter(blasts::device_id.eq(device_id))
                    .filter(blasts::id.eq(id))
                    .select(Blast::as_select())
                    .first(conn)
                    .optional()
            })
            .await
    }

    /// A page, newest first, and the number of matches. An empty `status`
    /// matches all.
    pub async fn list(
        &self,
        device_id: &str,
        status: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<(Vec<Blast>, i64)> {
        let (device_id, status) = (device_id.to_owned(), status.to_owned());
        self.db
            .run(move |conn| {
                let matches = || {
                    let q = blasts::table
                        .filter(blasts::device_id.eq(device_id.clone()))
                        .into_boxed();
                    if status.is_empty() {
                        q
                    } else {
                        q.filter(blasts::status.eq(status.clone()))
                    }
                };
                let total = matches().count().get_result(conn)?;
                let rows = matches()
                    .order((blasts::created_at.desc(), blasts::id.asc()))
                    .limit(limit)
                    .offset(offset)
                    .select(Blast::as_select())
                    .load(conn)?;
                Ok((rows, total))
            })
            .await
    }

    pub async fn recipients(
        &self,
        id: &str,
        status: &str,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<(Vec<Recipient>, i64)> {
        let (id, status) = (id.to_owned(), status.to_owned());
        self.db
            .run(move |conn| {
                let matches = || {
                    let q = blast_recipients::table
                        .filter(blast_recipients::blast_id.eq(id.clone()))
                        .into_boxed();
                    if status.is_empty() {
                        q
                    } else {
                        q.filter(blast_recipients::status.eq(status.clone()))
                    }
                };
                let total = matches().count().get_result(conn)?;
                let rows = matches()
                    .order(blast_recipients::row_num.asc())
                    .limit(limit)
                    .offset(offset)
                    .select(Recipient::as_select())
                    .load(conn)?;
                Ok((rows, total))
            })
            .await
    }

    /// `false` when the Blast's current state does not allow the action.
    pub async fn change_status(
        &self,
        device_id: &str,
        id: &str,
        action: Action,
    ) -> anyhow::Result<bool> {
        let (device_id, id) = (device_id.to_owned(), id.to_owned());
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    let row = blasts::table
                        .filter(blasts::device_id.eq(&device_id))
                        .filter(blasts::id.eq(&id));
                    let at = blasts::updated_at.eq(now_ms());
                    let changed = match action {
                        Action::Pause => {
                            diesel::update(row.filter(blasts::status.eq_any([QUEUED, RUNNING])))
                                .set((blasts::status.eq(PAUSED), at))
                                .execute(conn)?
                        }
                        Action::Resume => diesel::update(row.filter(blasts::status.eq(PAUSED)))
                            .set((blasts::status.eq(QUEUED), blasts::last_error.eq(""), at))
                            .execute(conn)?,
                        Action::Cancel => diesel::update(
                            row.filter(blasts::status.eq_any([QUEUED, RUNNING, PAUSED])),
                        )
                        .set((
                            blasts::status.eq(CANCELLED),
                            blasts::cancelled.eq(blasts::cancelled + blasts::pending),
                            blasts::pending.eq(0),
                            at,
                        ))
                        .execute(conn)?,
                    };
                    if changed == 1 && action == Action::Cancel {
                        diesel::update(
                            blast_recipients::table
                                .filter(blast_recipients::blast_id.eq(&id))
                                .filter(blast_recipients::status.eq(PENDING)),
                        )
                        .set(blast_recipients::status.eq(CANCELLED))
                        .execute(conn)?;
                    }
                    Ok(changed == 1)
                })
            })
            .await
    }

    fn is_blocked(&self, account: &str) -> bool {
        self.blocked
            .lock()
            .expect("blocked accounts")
            .contains_key(account)
    }

    /// Candidates for [`Self::claim`], which checks them again.
    pub async fn due(&self, now: i64) -> anyhow::Result<Vec<Due>> {
        self.flush_pauses().await;
        let mut due: Vec<Due> = self
            .db
            .run(move |conn| {
                sql_query(format!(
                    "SELECT b.id, b.device_id, b.account FROM blasts b WHERE {ELIGIBLE}
                     ORDER BY b.scheduled_at, b.created_at, b.id"
                ))
                .bind::<BigInt, _>(now)
                .load(conn)
            })
            .await?;
        due.retain(|b| !self.is_blocked(&b.account));
        Ok(due)
    }

    /// Take the next pending row of `due` under `message_id`, if the Blast is
    /// still eligible.
    pub async fn claim(
        &self,
        due: &Due,
        message_id: &str,
        now: i64,
    ) -> anyhow::Result<Option<(Blast, Recipient)>> {
        let (due, message_id, this) = (due.clone(), message_id.to_owned(), self.clone());
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    if this.is_blocked(&due.account) {
                        return Ok(None);
                    }
                    let claimed = sql_query(format!(
                        "UPDATE blasts AS b SET status = 'running', pending = pending - 1,
                            sending = 1, updated_at = ?1
                         WHERE b.device_id = ?2 AND b.id = ?3 AND {ELIGIBLE}"
                    ))
                    .bind::<BigInt, _>(now)
                    .bind::<Text, _>(&due.device_id)
                    .bind::<Text, _>(&due.id)
                    .execute(conn)?;
                    if claimed == 0 {
                        return Ok(None);
                    }
                    let mut row = blast_recipients::table
                        .filter(blast_recipients::blast_id.eq(&due.id))
                        .filter(blast_recipients::status.eq(PENDING))
                        .order(blast_recipients::row_num.asc())
                        .select(Recipient::as_select())
                        .first(conn)?;
                    diesel::update(blast_recipients::table.find((&due.id, row.row_num)))
                        .set((
                            blast_recipients::status.eq(SENDING),
                            blast_recipients::message_id.eq(&message_id),
                        ))
                        .execute(conn)?;
                    row.status = SENDING.into();
                    row.message_id = message_id;
                    let blast = blasts::table
                        .find(&due.id)
                        .select(Blast::as_select())
                        .first(conn)?;
                    Ok(Some((blast, row)))
                })
            })
            .await
    }

    /// Reserve the resolved destination of the active claim. `false` when
    /// another row of this Blast already targets it.
    pub async fn reserve(&self, id: &str, message_id: &str, jid: &str) -> anyhow::Result<bool> {
        let (id, message_id, jid) = (id.to_owned(), message_id.to_owned(), jid.to_owned());
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    let taken: i64 = blast_recipients::table
                        .filter(blast_recipients::blast_id.eq(&id))
                        .filter(blast_recipients::resolved_jid.eq(&jid))
                        .filter(blast_recipients::message_id.ne(&message_id))
                        .count()
                        .get_result(conn)?;
                    if taken > 0 {
                        return Ok(false);
                    }
                    let claimed = diesel::update(
                        blast_recipients::table
                            .filter(blast_recipients::blast_id.eq(&id))
                            .filter(blast_recipients::status.eq(SENDING))
                            .filter(blast_recipients::message_id.eq(&message_id)),
                    )
                    .set(blast_recipients::resolved_jid.eq(&jid))
                    .execute(conn)?;
                    if claimed == 1 {
                        Ok(true)
                    } else {
                        Err(DbError::NotFound)
                    }
                })
            })
            .await
    }

    /// Return an unsent claim to the queue; the account waits `retry_ms`.
    /// A cancellation in between owns the row, and a pause stays in force.
    /// `false` when the claim is gone (the slot was deleted).
    pub async fn release(
        &self,
        id: &str,
        message_id: &str,
        now: i64,
        retry_ms: i64,
    ) -> anyhow::Result<bool> {
        let (id, message_id) = (id.to_owned(), message_id.to_owned());
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    let Some((status, account)) = blasts::table
                        .filter(blasts::id.eq(&id))
                        .filter(blasts::sending.eq(1))
                        .select((blasts::status, blasts::account))
                        .first::<(String, String)>(conn)
                        .optional()?
                    else {
                        return Ok(false);
                    };
                    let cancelled = status == CANCELLED;
                    let row = diesel::update(
                        blast_recipients::table
                            .filter(blast_recipients::blast_id.eq(&id))
                            .filter(blast_recipients::status.eq(SENDING))
                            .filter(blast_recipients::message_id.eq(&message_id)),
                    )
                    .set((
                        blast_recipients::status.eq(if cancelled { CANCELLED } else { PENDING }),
                        blast_recipients::message_id.eq(""),
                        blast_recipients::resolved_jid.eq(None::<String>),
                    ))
                    .execute(conn)?;
                    if row == 0 {
                        return Ok(false);
                    }
                    sql_query(
                        "UPDATE blasts SET sending = 0,
                            status = CASE WHEN status = 'running' AND sent + failed + unknown = 0
                                THEN 'queued' ELSE status END,
                            pending = pending + ?1, cancelled = cancelled + ?2, updated_at = ?3
                         WHERE id = ?4",
                    )
                    .bind::<Integer, _>(i32::from(!cancelled))
                    .bind::<Integer, _>(i32::from(cancelled))
                    .bind::<BigInt, _>(now)
                    .bind::<Text, _>(&id)
                    .execute(conn)?;
                    if retry_ms > 0 {
                        extend_cooldown(conn, &account, now + retry_ms)?;
                    }
                    Ok(true)
                })
            })
            .await
    }

    /// Record how a claim ended. `false` when the claim is gone.
    pub async fn finish(
        &self,
        id: &str,
        message_id: &str,
        finish: &Finish,
        now: i64,
    ) -> anyhow::Result<bool> {
        let (status, reason) = match finish.clone() {
            Finish::Sent => (SENT, String::new()),
            Finish::Failed(reason) | Finish::Restricted(reason) => (FAILED, reason),
            Finish::Unknown(reason) => (UNKNOWN, reason),
        };
        let restricted = matches!(finish, Finish::Restricted(_));
        let (id, message_id) = (id.to_owned(), message_id.to_owned());
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    let row = diesel::update(
                        blast_recipients::table
                            .filter(blast_recipients::blast_id.eq(&id))
                            .filter(blast_recipients::status.eq(SENDING))
                            .filter(blast_recipients::message_id.eq(&message_id)),
                    )
                    .set((
                        blast_recipients::status.eq(status),
                        blast_recipients::last_error.eq(&reason),
                        blast_recipients::sent_at.eq((status == SENT).then_some(now)),
                    ))
                    .execute(conn)?;
                    if row == 0 {
                        return Ok(false);
                    }
                    finish_attempt(conn, &id, status, &reason, restricted, now)?;
                    Ok(true)
                })
            })
            .await
    }

    /// Run once before the worker starts: a send interrupted by a crash may
    /// have gone out, so its row becomes `unknown` and is never replayed.
    pub async fn recover(&self, now: i64) -> anyhow::Result<()> {
        const REASON: &str = "server restarted before send outcome was recorded";
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    diesel::delete(blast_cooldowns::table.filter(blast_cooldowns::next_at.le(now)))
                        .execute(conn)?;
                    let ids: Vec<String> = blasts::table
                        .filter(blasts::sending.eq(1))
                        .select(blasts::id)
                        .load(conn)?;
                    for id in ids {
                        diesel::update(
                            blast_recipients::table
                                .filter(blast_recipients::blast_id.eq(&id))
                                .filter(blast_recipients::status.eq(SENDING)),
                        )
                        .set((
                            blast_recipients::status.eq(UNKNOWN),
                            blast_recipients::last_error.eq(REASON),
                        ))
                        .execute(conn)?;
                        finish_attempt(conn, &id, UNKNOWN, REASON, false, now)?;
                    }
                    Ok(())
                })
            })
            .await
    }

    /// Pause every Blast of an account WhatsApp restricted. Claims stop at
    /// once; a failed write is retried by the worker.
    pub async fn pause_account(&self, account: &str, reason: &str) {
        self.blocked
            .lock()
            .expect("blocked accounts")
            .entry(account.to_owned())
            .or_insert_with(|| reason.to_owned());
        self.flush_pauses().await;
    }

    async fn flush_pauses(&self) {
        let waiting = self.blocked.lock().expect("blocked accounts").clone();
        for (account, reason) in waiting {
            let this = self.clone();
            let paused = self
                .db
                .run({
                    let account = account.clone();
                    move |conn| {
                        pause_blasts(conn, &account, &reason, now_ms())?;
                        // Still under the connection, so no claim runs between.
                        this.blocked
                            .lock()
                            .expect("blocked accounts")
                            .remove(&account);
                        Ok(())
                    }
                })
                .await;
            if let Err(error) = paused {
                tracing::warn!(%account, %error, "blast account pause pending, claims stay blocked");
            }
        }
    }

    /// Blasts whose attachment is still needed.
    pub async fn live_ids(&self) -> anyhow::Result<HashSet<String>> {
        self.db
            .run(|conn| {
                blasts::table
                    .filter(
                        blasts::status
                            .eq_any([QUEUED, RUNNING, PAUSED])
                            .or(blasts::sending.eq(1)),
                    )
                    .select(blasts::id)
                    .load(conn)
                    .map(|ids: Vec<String>| ids.into_iter().collect())
            })
            .await
    }

    /// Drop a removed slot's Blasts; returns `(id, asset_json)` of each.
    pub async fn delete_device(&self, device_id: &str) -> anyhow::Result<Vec<(String, String)>> {
        let device_id = device_id.to_owned();
        self.db
            .run(move |conn| {
                conn.immediate_transaction(|conn| {
                    let gone = blasts::table
                        .filter(blasts::device_id.eq(&device_id))
                        .select((blasts::id, blasts::asset_json))
                        .load::<(String, String)>(conn)?;
                    for (id, _) in &gone {
                        diesel::delete(
                            blast_recipients::table.filter(blast_recipients::blast_id.eq(id)),
                        )
                        .execute(conn)?;
                    }
                    diesel::delete(blasts::table.filter(blasts::device_id.eq(&device_id)))
                        .execute(conn)?;
                    Ok(gone)
                })
            })
            .await
    }
}
