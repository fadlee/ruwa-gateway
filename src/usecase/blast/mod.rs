//! Blast: one message template sent to the recipients of a CSV file, one at
//! a time per account (GOWA `usecase/blast.go`).
//!
//! [`BlastService`] is what the HTTP layer talks to; [`Worker`] claims due
//! recipients and sends them through a [`Backend`].

use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

pub mod assets;
pub mod attempt;
pub mod csv;
pub mod dispatch;
mod worker;

pub use attempt::{Attempt, Stage};
pub use csv::Preview;
pub use worker::Worker;

use super::schedule::{ScheduleOptions, time::parse_options};
use crate::{
    device::{DeviceInstance, DeviceManager},
    error::{ApiError, ApiResult},
    media::Upload,
    storage::blast::{Action, Blast, BlastStore, NewRecipient, QUEUED, Recipient},
};

/// Shown on a Blast paused by error 463.
pub const REACHOUT_REASON: &str =
    "WhatsApp restricted this account (463). Check the account before resuming.";

const DEFAULT_INTERVAL: i64 = 2;
const DEFAULT_LIMIT: i64 = 25;
const STATUSES: [&str; 5] = ["queued", "running", "paused", "completed", "cancelled"];
const RECIPIENT_STATUSES: [&str; 6] = [
    "pending",
    "sending",
    "sent",
    "failed",
    "unknown",
    "cancelled",
];

/// Unix milliseconds.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// What the worker needs from the outside world.
pub trait Backend: Send + Sync + 'static {
    /// The account paired to a slot, while it is connected and logged in.
    fn account(&self, device_id: &str) -> impl Future<Output = Option<String>> + Send;
    fn new_message_id(&self, device_id: &str) -> impl Future<Output = String> + Send;
    /// Send one recipient under its pinned message id. `attempt` tells how
    /// far an unsuccessful send got.
    fn send(
        &self,
        blast: &Blast,
        row: &Recipient,
        attempt: Attempt,
    ) -> impl Future<Output = ApiResult<()>> + Send;
}

#[derive(Debug, Clone, Default)]
pub struct BlastRequest {
    pub name: String,
    pub sender_ref: String,
    pub message_type: String,
    pub template: String,
    pub scheduled_at: String,
    pub timezone: String,
    pub interval_seconds: Option<i64>,
    pub csv: Upload,
    pub media: Option<Upload>,
}

impl BlastRequest {
    fn interval(&self) -> i64 {
        self.interval_seconds.unwrap_or(DEFAULT_INTERVAL)
    }

    /// Only the CSV was sent: the first preview, which discovers its columns.
    fn is_csv_only(&self) -> bool {
        self.name.is_empty()
            && self.message_type.is_empty()
            && self.template.is_empty()
            && self.scheduled_at.is_empty()
            && self.timezone.is_empty()
            && self.interval_seconds.is_none()
            && self.media.is_none()
    }

    /// GOWA `ValidateBlast`; returns when the Blast starts, unix milliseconds.
    fn validate(&self, now: i64) -> ApiResult<i64> {
        let mut errors = BTreeMap::new();
        if self.name.is_empty() {
            errors.insert("Name", "cannot be blank".to_owned());
        }
        if self.message_type.is_empty() {
            errors.insert("MessageType", "cannot be blank".to_owned());
        } else if !["text", "image", "video", "file"].contains(&self.message_type.as_str()) {
            errors.insert("MessageType", "must be a valid value".to_owned());
        }
        super::chat::ozzo(errors)?;
        if !csv::valid_text(self.name.as_bytes()) {
            return Err(ApiError::validation(
                "blast name must be UTF-8 without NUL bytes",
            ));
        }
        if self.name.trim().is_empty() {
            return Err(ApiError::validation("name is required"));
        }
        if !(2..=60).contains(&self.interval()) {
            return Err(ApiError::validation(
                "interval_seconds must be between 2 and 60",
            ));
        }
        let kind = self.message_type.as_str();
        match &self.media {
            None if kind == "text" && !self.template.trim().is_empty() => {}
            _ if kind == "text" => {
                return Err(ApiError::validation(
                    "text requires a template and no attachment",
                ));
            }
            Some(upload) if !upload.bytes.is_empty() => assets::check_declared(kind, upload)?,
            _ => {
                return Err(ApiError::validation(format!(
                    "a nonempty {kind} attachment is required"
                )));
            }
        }
        let options = ScheduleOptions {
            scheduled_at: self.scheduled_at.clone(),
            timezone: self.timezone.clone(),
            ..Default::default()
        };
        let spec = parse_options(&options, utc(now))?;
        Ok(spec.map_or(now, |spec| spec.scheduled_at.timestamp_millis()))
    }

    /// Identifies a retried request by its fields and files.
    fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        let fields = json!([
            self.name,
            self.message_type,
            self.template,
            self.interval_seconds,
            self.scheduled_at,
            self.timezone,
        ]);
        hash.update(fields.to_string());
        for file in std::iter::once(&self.csv).chain(&self.media) {
            hash.update(json!([file.filename, file.content_type, file.bytes.len()]).to_string());
            hash.update(&file.bytes);
        }
        hex::encode(hash.finalize())
    }
}

fn utc(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

fn timestamp(ms: i64) -> String {
    utc(ms).to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

/// Bound to the slot's creation time, so it changes when a deleted slot's
/// name is used again.
fn slot_ref(device: &DeviceInstance, purpose: &str, value: &str) -> String {
    let created = crate::events::rfc3339(device.created_at());
    let parts = ["gowa-blast-v2", purpose, &created, device.id(), value];
    hex::encode(Sha256::digest(parts.join("\0")))
}

/// GOWA `sender_ref`: an opaque reference to the account paired to this
/// slot, empty when unpaired.
pub fn sender_ref(device: &DeviceInstance) -> String {
    device
        .jid()
        .map(|jid| slot_ref(device, "sender", &jid))
        .unwrap_or_default()
}

/// GOWA `blastView`.
fn view(b: &Blast) -> Value {
    let mut v = json!({
        "id": b.id,
        "name": b.name,
        "message_type": b.message_type,
        "interval_seconds": b.interval_seconds,
        "scheduled_at": timestamp(b.scheduled_at),
        "created_at": timestamp(b.created_at),
        "updated_at": timestamp(b.updated_at),
        "status": b.status,
        "total": b.total(),
        "pending": b.pending,
        "sending": b.sending,
        "sent": b.sent,
        "failed": b.failed,
        "unknown": b.unknown,
        "cancelled": b.cancelled,
    });
    if !b.last_error.is_empty() {
        v["last_error"] = b.last_error.clone().into();
    }
    v
}

fn recipient_view(r: &Recipient) -> Value {
    let mut v = json!({
        "row": r.row_num,
        "phone": r.phone,
        "message": r.message,
        "status": r.status,
    });
    if !r.message_id.is_empty() {
        v["message_id"] = r.message_id.clone().into();
    }
    if !r.last_error.is_empty() {
        v["last_error"] = r.last_error.clone().into();
    }
    if let Some(at) = r.sent_at {
        v["sent_at"] = timestamp(at).into();
    }
    v
}

/// `status`, `limit` and `offset` of a list; a missing limit is `None`.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub status: String,
    pub limit: Option<i64>,
    pub offset: i64,
}

impl Filter {
    /// GOWA `ValidateBlastFilter`; returns the limit.
    fn validate(&self, statuses: &[&str]) -> ApiResult<i64> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT);
        let mut errors = BTreeMap::new();
        if !self.status.is_empty() && !statuses.contains(&self.status.as_str()) {
            errors.insert("Status", "must be a valid value".to_owned());
        }
        if limit < 1 {
            errors.insert("Limit", "must be no less than 1".to_owned());
        } else if limit > 1000 {
            errors.insert("Limit", "must be no greater than 1000".to_owned());
        }
        if self.offset < 0 {
            errors.insert("Offset", "must be no less than 0".to_owned());
        }
        super::chat::ozzo(errors)?;
        Ok(limit)
    }

    fn page(&self, data: Vec<Value>, limit: i64, total: i64) -> Value {
        json!({
            "data": data,
            "pagination": { "total": total, "limit": limit, "offset": self.offset },
        })
    }
}

type KeyLocks = Arc<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>>;

#[derive(Clone)]
pub struct BlastService {
    store: BlastStore,
    devices: Arc<DeviceManager>,
    root: PathBuf,
    clock: Clock,
    /// Wakes the worker before its next tick.
    wake: Arc<Notify>,
    /// Creations in progress per Idempotency-Key.
    keys: KeyLocks,
}

impl BlastService {
    /// `root` holds the attachments (`storages/blasts`).
    pub fn new(devices: Arc<DeviceManager>, root: PathBuf) -> Self {
        Self::with_clock(
            devices,
            root,
            Arc::new(|| chrono::Utc::now().timestamp_millis()),
        )
    }

    pub fn with_clock(devices: Arc<DeviceManager>, root: PathBuf, clock: Clock) -> Self {
        Self {
            store: devices.blasts().clone(),
            devices,
            root,
            clock,
            wake: Arc::default(),
            keys: Arc::default(),
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    /// A request can still hold a slot that was deleted, or replaced by a new
    /// one with the same name.
    async fn is_current(&self, device: &Arc<DeviceInstance>) -> bool {
        self.devices
            .get(device.id())
            .await
            .is_some_and(|current| Arc::ptr_eq(&current, device))
    }

    /// Validate the whole request. The attachment and every row are checked,
    /// but only creation keeps the rendered rows.
    async fn prepare(
        &self,
        req: &Arc<BlastRequest>,
        create: bool,
    ) -> ApiResult<(Preview, Vec<NewRecipient>, i64)> {
        let is_csv = std::path::Path::new(&req.csv.filename)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"));
        if !is_csv {
            return Err(ApiError::validation("recipients_csv must be a CSV file"));
        }
        let csv_only = !create && req.is_csv_only();
        let at = if csv_only {
            self.now()
        } else {
            req.validate(self.now())?
        };
        if let Some(upload) = &req.media {
            assets::check_decodable(&req.message_type, upload).await?;
        }
        let job = req.clone();
        let (preview, rows) = tokio::task::spawn_blocking(move || {
            let template = (!csv_only).then_some(job.template.as_str());
            csv::parse(&job.csv.bytes, template, job.interval() as usize, create)
        })
        .await
        .map_err(ApiError::internal)??;
        if create && (preview.invalid > 0 || preview.valid == 0) {
            return Err(ApiError::validation(format!(
                "cannot start blast: {} valid, {} invalid recipients. Check the CSV preview",
                preview.valid, preview.invalid
            )));
        }
        Ok((preview, rows, at))
    }

    pub async fn preview(&self, device: &DeviceInstance, req: BlastRequest) -> ApiResult<Preview> {
        let req = Arc::new(req);
        let (mut preview, _, _) = self.prepare(&req, false).await?;
        if !req.message_type.is_empty() {
            preview.sender_ref = sender_ref(device);
        }
        Ok(preview)
    }

    pub async fn create(
        &self,
        device: &Arc<DeviceInstance>,
        req: BlastRequest,
        idempotency_key: Option<&str>,
    ) -> ApiResult<Value> {
        let account = device.jid().ok_or_else(ApiError::not_logged_in)?;
        let changed = || device_state("the sending account changed. Preview the blast again");
        let wrong_sender = !req.sender_ref.is_empty() && req.sender_ref != sender_ref(device);
        let (mut id, mut request_hash) = (uuid::Uuid::new_v4().to_string(), String::new());
        let mut _key_guard = None;
        if let Some(key) = idempotency_key {
            id = slot_ref(device, "job", key);
            _key_guard = Some(self.lock_key(&id).await);
            request_hash = req.fingerprint();
            let prior = self.store.get(device.id(), &id).await;
            if let Some(prior) = prior.map_err(ApiError::internal)? {
                if !self.is_current(device).await {
                    return Err(ApiError::not_found("device not found"));
                }
                if prior.account != account || prior.request_hash != request_hash {
                    return Err(ApiError::new(
                        axum::http::StatusCode::CONFLICT,
                        "IDEMPOTENCY_KEY_REUSED",
                        "Idempotency-Key was already used for another blast",
                    ));
                }
                if wrong_sender {
                    return Err(changed());
                }
                return Ok(view(&prior));
            }
        }
        if wrong_sender {
            return Err(changed());
        }
        let req = Arc::new(req);
        let (_, rows, scheduled_at) = self.prepare(&req, true).await?;
        let asset_json = match &req.media {
            Some(upload) => assets::persist(&self.root, &id, upload)
                .await
                .map_err(ApiError::internal)?,
            None => String::new(),
        };
        let now = self.now();
        let blast = Blast {
            id,
            device_id: device.id().to_owned(),
            account,
            name: req.name.trim().to_owned(),
            message_type: req.message_type.clone(),
            asset_json,
            request_hash,
            interval_seconds: req.interval() as i32,
            scheduled_at,
            created_at: now,
            updated_at: now,
            status: QUEUED.into(),
            last_error: String::new(),
            pending: rows.len() as i32,
            sending: 0,
            sent: 0,
            failed: 0,
            unknown: 0,
            cancelled: 0,
        };
        let stored = self
            .enqueue(device, &blast, rows)
            .await
            .map_err(|refused| match refused {
                Some(error) => error,
                None if req.sender_ref.is_empty() => ApiError::not_found("device not found"),
                None => changed(),
            });
        if let Err(error) = stored {
            assets::remove(&self.root, &blast.id, &blast.asset_json);
            return Err(error);
        }
        self.wake.notify_one();
        Ok(view(&blast))
    }

    /// Commit under the slot's login lock, which deleting a slot also holds.
    /// `Err(None)` when the slot or its account changed meanwhile.
    async fn enqueue(
        &self,
        device: &Arc<DeviceInstance>,
        blast: &Blast,
        rows: Vec<NewRecipient>,
    ) -> Result<(), Option<ApiError>> {
        let _guard = device.login_lock.lock().await;
        if !self.is_current(device).await || device.jid().as_ref() != Some(&blast.account) {
            return Err(None);
        }
        self.store
            .create(blast.clone(), rows)
            .await
            .map_err(|e| Some(ApiError::internal(e)))
    }

    async fn lock_key(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut keys = self.keys.lock().expect("blast keys");
            keys.retain(|_, lock| lock.strong_count() > 0);
            match keys.get(id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    keys.insert(id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        lock.lock_owned().await
    }

    pub async fn list(&self, device: &DeviceInstance, filter: &Filter) -> ApiResult<Value> {
        let limit = filter.validate(&STATUSES)?;
        let (jobs, total) = self
            .store
            .list(device.id(), &filter.status, limit, filter.offset)
            .await
            .map_err(ApiError::internal)?;
        Ok(filter.page(jobs.iter().map(view).collect(), limit, total))
    }

    async fn find(&self, device: &DeviceInstance, id: &str) -> ApiResult<Blast> {
        self.store
            .get(device.id(), id)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::not_found("blast not found"))
    }

    pub async fn get(&self, device: &DeviceInstance, id: &str) -> ApiResult<Value> {
        Ok(view(&self.find(device, id).await?))
    }

    pub async fn recipients(
        &self,
        device: &DeviceInstance,
        id: &str,
        filter: &Filter,
    ) -> ApiResult<Value> {
        let limit = filter.validate(&RECIPIENT_STATUSES)?;
        self.find(device, id).await?;
        let (rows, total) = self
            .store
            .recipients(id, &filter.status, limit, filter.offset)
            .await
            .map_err(ApiError::internal)?;
        Ok(filter.page(rows.iter().map(recipient_view).collect(), limit, total))
    }

    pub async fn action(
        &self,
        device: &Arc<DeviceInstance>,
        id: &str,
        action: Action,
    ) -> ApiResult<Value> {
        // Serialized with deleting the slot, not with sends.
        let _guard = device.login_lock.lock().await;
        if !self.is_current(device).await {
            return Err(ApiError::not_found("blast not found"));
        }
        let blast = self.find(device, id).await?;
        if action == Action::Resume && device.jid().as_ref() != Some(&blast.account) {
            return Err(device_state(
                "reconnect the original WhatsApp account before resuming",
            ));
        }
        let changed = self
            .store
            .change_status(device.id(), id, action)
            .await
            .map_err(ApiError::internal)?;
        if !changed {
            let verb = match action {
                Action::Pause => "pause",
                Action::Resume => "resume",
                Action::Cancel => "cancel",
            };
            return Err(ApiError::validation(format!(
                "cannot {verb} this blast in its current state"
            )));
        }
        self.wake.notify_one();
        let blast = self.find(device, id).await?;
        // With a send in flight, the worker removes the attachment after it.
        if action == Action::Cancel && blast.sending == 0 {
            assets::remove(&self.root, id, &blast.asset_json);
        }
        Ok(view(&blast))
    }

    /// Drop a removed slot's Blasts and their attachments.
    pub async fn delete_device(&self, device_id: &str) {
        match self.store.delete_device(device_id).await {
            Ok(gone) => {
                for (id, asset_json) in gone {
                    assets::remove(&self.root, &id, &asset_json);
                }
            }
            Err(error) => tracing::warn!(%device_id, %error, "failed to delete blasts"),
        }
    }
}

/// GOWA `DeviceStateError`.
fn device_state(message: &str) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::CONFLICT,
        "DEVICE_NOT_READY",
        message,
    )
}

#[cfg(test)]
mod tests;
