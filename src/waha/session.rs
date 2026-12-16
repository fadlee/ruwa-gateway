//! WAHA sessions over device slots: a session is a slot whose id is the
//! session name. Status follows the GOWS engine (`STOPPED`, `STARTING`,
//! `SCAN_QR_CODE`, `WORKING`, `FAILED`); the WAHA `config` and the
//! "was running" flag live in `waha_sessions`.

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use serde_json::{Map, Value, json};
use tokio::sync::RwLock;

use super::{
    error::{WahaError, WahaResult},
    ids,
    webhook::{Sender, Target, WebhookConfig},
};
use crate::{
    device::{DeviceInstance, DeviceManager},
    storage::waha_session::WahaSessionStore,
};

/// How long WAHA waits for a session to reach the expected status.
const STATUS_WAIT: Duration = Duration::from_secs(10);
const STATUS_POLL: Duration = Duration::from_millis(500);
const HISTORY: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Starting,
    ScanQrCode,
    Working,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "STOPPED",
            Self::Starting => "STARTING",
            Self::ScanQrCode => "SCAN_QR_CODE",
            Self::Working => "WORKING",
            Self::Failed => "FAILED",
        }
    }
}

/// `SessionConfig.ignore`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ignore {
    pub status: bool,
    pub groups: bool,
    pub channels: bool,
    pub broadcast: bool,
}

impl Ignore {
    /// Whether events from `chat` are dropped.
    pub fn chat(&self, chat: &str) -> bool {
        if chat == "status@broadcast" {
            return self.status;
        }
        if chat.ends_with("@g.us") {
            return self.groups;
        }
        if chat.ends_with("@newsletter") {
            return self.channels;
        }
        if chat.ends_with("@broadcast") {
            return self.broadcast;
        }
        false
    }
}

/// Process-wide WAHA settings.
#[derive(Debug, Clone)]
pub struct Settings {
    pub base_url: String,
    pub files_dir: PathBuf,
    pub files_lifetime: Option<Duration>,
    pub download_media: bool,
    pub global_webhook: Option<Target>,
    /// `WAHA_SESSION_CONFIG_IGNORE_*` defaults.
    pub ignore: IgnoreDefaults,
    pub worker_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IgnoreDefaults {
    pub status: Option<bool>,
    pub groups: Option<bool>,
    pub channels: Option<bool>,
    pub broadcast: Option<bool>,
}

struct State {
    status: Status,
    history: VecDeque<(Status, i64)>,
    /// `SessionConfig` as the client sent it (`null` when none).
    config: Value,
    targets: Vec<Target>,
    ignore: Ignore,
}

pub struct Session {
    pub name: String,
    pub device: Arc<DeviceInstance>,
    state: StdMutex<State>,
    activity: StdMutex<Option<i64>>,
    seen: StdMutex<Distinct>,
    pub presences: super::presence::Cache,
    /// Group member tags seen in messages.
    pub tags: super::groups::Tags,
    /// Profile picture URLs by chat id, kept a day (WAHA `profilePictures`).
    pub pictures: super::cache::TtlCache<Option<String>>,
    /// Latest ack per own message id (the chat store keeps none).
    pub acks: super::cache::TtlCache<i64>,
}

/// WAHA `DistinctAck` / `DistinctMessages`: keys seen since the last flush
/// (every 60 s) are dropped.
struct Distinct {
    keys: std::collections::HashSet<String>,
    flushed: std::time::Instant,
}

const DISTINCT_FLUSH: Duration = Duration::from_secs(60);

impl Session {
    pub fn status(&self) -> Status {
        self.state.lock().expect("session state").status
    }

    pub fn config(&self) -> Value {
        self.state.lock().expect("session state").config.clone()
    }

    pub fn ignore(&self) -> Ignore {
        self.state.lock().expect("session state").ignore
    }

    pub fn metadata(&self) -> Option<Value> {
        self.state
            .lock()
            .expect("session state")
            .config
            .get("metadata")
            .filter(|m| !m.is_null())
            .cloned()
    }

    fn targets(&self) -> Vec<Target> {
        self.state.lock().expect("session state").targets.clone()
    }

    /// Whether `key` is new since the last flush (and remember it).
    pub fn first_seen(&self, key: String) -> bool {
        let mut seen = self.seen.lock().expect("distinct");
        if seen.flushed.elapsed() >= DISTINCT_FLUSH {
            seen.keys.clear();
            seen.flushed = std::time::Instant::now();
        }
        seen.keys.insert(key)
    }

    pub fn touch(&self) {
        *self.activity.lock().expect("activity") = Some(chrono::Utc::now().timestamp_millis());
    }

    /// WAHA `MeInfo`, once paired and connected.
    /// WAHA `getContactProfilePicture`: cached a day unless `refresh`;
    /// `None` without a picture, when hidden, or on failure.
    pub async fn picture(&self, chat_id: &str, refresh: bool) -> Option<String> {
        let key = ids::to_cus(chat_id);
        if !refresh && let Some(url) = self.pictures.get(&key) {
            return url;
        }
        if chat_id.ends_with("@broadcast") {
            return None;
        }
        let client = self.device.client()?;
        let jid = crate::wa::jid::parse_jid(&ids::to_jid(chat_id)).ok()?;
        let url = crate::usecase::user::picture_url(&client, &jid.to_non_ad()).await;
        self.pictures.set(&key, url.clone());
        url
    }

    pub fn me(&self) -> Option<Value> {
        let client = self.device.client()?;
        let pn = client.pn()?;
        let mut me = Map::new();
        me.insert("id".into(), ids::to_cus(&pn.to_non_ad().to_string()).into());
        if let Some(lid) = client.lid() {
            me.insert("lid".into(), lid.to_non_ad().to_string().into());
        }
        me.insert("jid".into(), pn.to_string().into());
        me.insert("pushName".into(), client.push_name().into());
        Some(Value::Object(me))
    }

    /// `SessionDTO`.
    pub fn dto(&self) -> Value {
        json!({
            "name": self.name,
            "status": self.status().as_str(),
            "config": self.config(),
        })
    }

    /// `SessionInfo`; the single-session view adds `engine`.
    pub fn info(&self, detailed: bool) -> Value {
        let activity = *self.activity.lock().expect("activity");
        let mut info = json!({
            "name": self.name,
            "me": self.me(),
            "presence": Value::Null,
            "timestamps": {"activity": activity},
            "status": self.status().as_str(),
            "config": self.config(),
        });
        if detailed {
            info["engine"] = json!({"engine": super::ENGINE});
        }
        info
    }
}

fn parse_config(config: &Value, defaults: IgnoreDefaults) -> WahaResult<(Vec<Target>, Ignore)> {
    let webhooks: Vec<WebhookConfig> = match config.get("webhooks") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| WahaError::bad_request(format!("config.webhooks: {e}")))?,
    };
    let flag = |key: &str, default: Option<bool>| {
        config
            .get("ignore")
            .and_then(|i| i.get(key))
            .and_then(Value::as_bool)
            .or(default)
            .unwrap_or(false)
    };
    let ignore = Ignore {
        status: flag("status", defaults.status),
        groups: flag("groups", defaults.groups),
        channels: flag("channels", defaults.channels),
        broadcast: flag("broadcast", defaults.broadcast),
    };
    Ok((
        webhooks.iter().filter_map(Target::from_config).collect(),
        ignore,
    ))
}

/// `config.proxy` → the slot's proxy URL (`""` without one).
fn config_proxy(config: &Value) -> WahaResult<String> {
    let Some(proxy) = config.get("proxy").filter(|p| !p.is_null()) else {
        return Ok(String::new());
    };
    let field = |k: &str| proxy.get(k).and_then(Value::as_str).unwrap_or_default();
    let server = field("server").trim();
    if server.is_empty() {
        return Ok(String::new());
    }
    let url = super::config::proxy_url(server, "http", field("username"), field("password"));
    crate::wa::proxy::ProxyUrl::parse(&url)
        .map_err(|e| WahaError::bad_request(format!("config.proxy: {e}")))?;
    Ok(url)
}

pub struct Waha {
    pub manager: Arc<DeviceManager>,
    pub store: WahaSessionStore,
    pub settings: Settings,
    sessions: RwLock<BTreeMap<String, Arc<Session>>>,
    sender: Sender,
}

impl Waha {
    pub async fn load(
        manager: Arc<DeviceManager>,
        store: WahaSessionStore,
        settings: Settings,
    ) -> anyhow::Result<Arc<Self>> {
        let waha = Arc::new(Self {
            manager,
            store,
            settings,
            sessions: RwLock::new(BTreeMap::new()),
            sender: Sender::new()?,
        });
        let records: BTreeMap<String, _> = waha
            .store
            .all()
            .await?
            .into_iter()
            .map(|r| (r.device_id.clone(), r))
            .collect();
        for device in waha.manager.list().await {
            let config = records
                .get(device.id())
                .and_then(|r| serde_json::from_str::<Value>(&r.config).ok())
                .filter(|c| c.as_object().is_some_and(|o| !o.is_empty()))
                .unwrap_or(Value::Null);
            let (targets, ignore) = parse_config(&config, waha.settings.ignore)
                .unwrap_or_else(|e| {
                    tracing::warn!(session = %device.id(), body = %e.body, "ignoring invalid stored session config");
                    (Vec::new(), Ignore::default())
                });
            waha.insert(device, config, targets, ignore).await;
        }
        Ok(waha)
    }

    async fn insert(
        &self,
        device: Arc<DeviceInstance>,
        config: Value,
        targets: Vec<Target>,
        ignore: Ignore,
    ) -> Arc<Session> {
        let session = Arc::new(Session {
            name: device.id().to_owned(),
            device,
            state: StdMutex::new(State {
                status: Status::Stopped,
                history: VecDeque::new(),
                config,
                targets,
                ignore,
            }),
            activity: StdMutex::new(None),
            presences: Default::default(),
            tags: Default::default(),
            pictures: super::cache::TtlCache::new(Duration::from_secs(24 * 60 * 60)),
            acks: super::cache::TtlCache::new(Duration::from_secs(7 * 24 * 60 * 60)),
            seen: StdMutex::new(Distinct {
                keys: Default::default(),
                flushed: std::time::Instant::now(),
            }),
        });
        self.sessions
            .write()
            .await
            .insert(session.name.clone(), session.clone());
        session
    }

    /// Autostart decision at boot: sessions that were running (or every
    /// paired one never managed by WAHA mode), all with
    /// `WHATSAPP_RESTART_ALL_SESSIONS`, plus `WHATSAPP_START_SESSION`.
    pub async fn autostart(self: &Arc<Self>, restart_all: bool, start: &[String]) {
        let records: BTreeMap<String, Option<bool>> = match self.store.all().await {
            Ok(r) => r.into_iter().map(|r| (r.device_id, r.autostart)).collect(),
            Err(error) => {
                tracing::error!(%error, "could not read WAHA sessions");
                BTreeMap::new()
            }
        };
        for name in start.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if self.get(name).await.is_none()
                && let Err(error) = self.create(Some(name.to_owned()), Value::Null).await
            {
                tracing::error!(session = name, body = %error.body, "could not create session");
            }
        }
        for session in self.list().await {
            let wanted = restart_all
                || start.iter().any(|s| s.trim() == session.name)
                || match records.get(&session.name).copied().flatten() {
                    Some(flag) => flag,
                    None => session.device.has_session(),
                };
            if wanted && let Err(error) = self.start(&session).await {
                tracing::error!(session = %session.name, body = %error.body, "could not start session");
            }
        }
    }

    pub async fn list(&self) -> Vec<Arc<Session>> {
        self.sessions.read().await.values().cloned().collect()
    }

    pub async fn get(&self, name: &str) -> Option<Arc<Session>> {
        self.sessions.read().await.get(name).cloned()
    }

    /// The session or WAHA's 404 (`GET /api/sessions/{session}`).
    pub async fn get_or_404(&self, name: &str) -> WahaResult<Arc<Session>> {
        self.get(name)
            .await
            .ok_or_else(|| WahaError::not_found("Session not found"))
    }

    /// WAHA `getWorkingSession`: wait for `WORKING`, else 422.
    pub async fn working(&self, name: &str) -> WahaResult<Arc<Session>> {
        let Some(session) = self.get(name).await else {
            return Err(WahaError::object(
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                json!({"error": format!("Session \"{name}\" does not exist"), "session": name}),
            ));
        };
        self.wait_status(&session, &[Status::Working]).await?;
        Ok(session)
    }

    /// Wait up to 10 s for one of `expected`, else WAHA's 422.
    pub async fn wait_status(&self, session: &Session, expected: &[Status]) -> WahaResult<()> {
        let deadline = tokio::time::Instant::now() + STATUS_WAIT;
        loop {
            let status = session.status();
            if expected.contains(&status) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(WahaError::object(
                    axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                    json!({
                        "error": "Session status is not as expected. Try again later or restart the session",
                        "session": session.name,
                        "status": status.as_str(),
                        "expected": expected.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
                    }),
                ));
            }
            tokio::time::sleep(STATUS_POLL).await;
        }
    }

    /// `POST /api/sessions`: name defaults to `session_<ulid>`.
    pub async fn create(&self, name: Option<String>, config: Value) -> WahaResult<Arc<Session>> {
        let name = name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("session_{}", super::ulid().to_lowercase()));
        if self.get(&name).await.is_some() || self.manager.get(&name).await.is_some() {
            return Err(WahaError::unprocessable(format!(
                "Session '{name}' already exists. Use PUT to update it."
            )));
        }
        let (targets, ignore) = parse_config(&config, self.settings.ignore)?;
        let proxy = config_proxy(&config)?;
        let device = self.manager.create(&name).await?;
        if !proxy.is_empty() {
            device.set_proxy(&proxy).await?;
        }
        self.save_config(&name, &config).await?;
        Ok(self.insert(device, config, targets, ignore).await)
    }

    async fn save_config(&self, name: &str, config: &Value) -> WahaResult<()> {
        let raw = if config.is_null() {
            "{}".to_owned()
        } else {
            config.to_string()
        };
        self.store
            .set_config(name, &raw, crate::device::now())
            .await?;
        Ok(())
    }

    async fn set_autostart(&self, name: &str, on: bool) {
        if let Err(error) = self
            .store
            .set_autostart(name, on, crate::device::now())
            .await
        {
            tracing::warn!(session = name, %error, "could not record session autostart");
        }
    }

    /// `PUT /api/sessions/{session}`: stop, replace the config, start again
    /// when it was running.
    pub async fn update(&self, session: &Arc<Session>, config: Value) -> WahaResult<()> {
        let (targets, ignore) = parse_config(&config, self.settings.ignore)?;
        let proxy = config_proxy(&config)?;
        let was_running = session.device.is_running().await;
        if was_running {
            self.stop_inner(session).await;
        }
        session.device.set_proxy(&proxy).await?;
        self.save_config(&session.name, &config).await?;
        {
            let mut state = session.state.lock().expect("session state");
            state.config = config;
            state.targets = targets;
            state.ignore = ignore;
        }
        if was_running {
            self.start(session).await?;
        }
        Ok(())
    }

    /// `POST .../start`: idempotent.
    pub async fn start(&self, session: &Arc<Session>) -> WahaResult<()> {
        self.set_autostart(&session.name, true).await;
        if session.device.is_running().await {
            return Ok(());
        }
        let _guard = session.device.login_lock.lock().await;
        session
            .device
            .start(&self.manager, None)
            .await
            .map_err(WahaError::internal)?;
        // The observer reports `Started` too; set it now so the response
        // already says STARTING, unless events moved it further.
        if matches!(session.status(), Status::Stopped | Status::Failed) {
            self.set_status(session, Status::Starting, None);
        }
        Ok(())
    }

    async fn stop_inner(&self, session: &Arc<Session>) {
        session.device.stop().await;
        self.set_status(session, Status::Stopped, None);
    }

    /// `POST .../stop`.
    pub async fn stop(&self, session: &Arc<Session>) {
        self.set_autostart(&session.name, false).await;
        self.stop_inner(session).await;
    }

    /// `POST .../restart`.
    pub async fn restart(&self, session: &Arc<Session>) -> WahaResult<()> {
        self.stop_inner(session).await;
        self.start(session).await
    }

    /// `POST .../logout`: unlink and wipe auth; start again when it was
    /// running, for a new QR.
    pub async fn logout(&self, session: &Arc<Session>) -> WahaResult<()> {
        let was_running = session.device.is_running().await;
        {
            let _guard = session.device.login_lock.lock().await;
            session.device.logout().await;
        }
        self.set_status(session, Status::Stopped, None);
        if was_running {
            self.start(session).await?;
        }
        Ok(())
    }

    /// `DELETE /api/sessions/{session}`: unlink, stop, delete everything.
    pub async fn delete(&self, session: &Arc<Session>) -> WahaResult<()> {
        self.set_status(session, Status::Stopped, None);
        self.sessions.write().await.remove(&session.name);
        self.manager
            .remove(&session.name)
            .await
            .map_err(WahaError::from)
    }

    /// Record a status and emit `session.status` when it changed.
    pub fn set_status(&self, session: &Arc<Session>, status: Status, data: Option<Value>) {
        let history: Vec<(Status, i64)> = {
            let mut state = session.state.lock().expect("session state");
            if state.status == status {
                return;
            }
            state.status = status;
            state
                .history
                .push_back((status, chrono::Utc::now().timestamp_millis()));
            while state.history.len() > HISTORY {
                state.history.pop_front();
            }
            state.history.iter().copied().collect()
        };
        tracing::info!(session = %session.name, status = status.as_str(), "session status");
        self.emit(
            session,
            "session.status",
            status_payload(&session.name, status, &history, data),
        );
    }

    /// Deliver `event` to the global webhook and the session's webhooks
    /// that subscribe to it.
    pub fn emit(&self, session: &Session, event: &str, payload: Value) {
        let targets: Vec<Target> = self
            .settings
            .global_webhook
            .iter()
            .cloned()
            .chain(session.targets())
            .filter(|t| t.wants(event))
            .collect();
        if targets.is_empty() {
            return;
        }
        let envelope = self.envelope(session, event, payload);
        for target in &targets {
            self.sender.send(target, &envelope);
        }
    }

    /// WAHA `populateSessionInfo`.
    pub fn envelope(&self, session: &Session, event: &str, payload: Value) -> Value {
        envelope(
            &session.name,
            session.metadata(),
            session.me(),
            event,
            payload,
            self.settings.worker_id.as_deref(),
        )
    }
}

/// The webhook body WAHA posts for `event` (`WAHAWebhook*`).
pub fn envelope(
    session: &str,
    metadata: Option<Value>,
    me: Option<Value>,
    event: &str,
    payload: Value,
    worker_id: Option<&str>,
) -> Value {
    let mut env = Map::new();
    env.insert(
        "id".into(),
        format!("evt_{}", super::ulid().to_lowercase()).into(),
    );
    env.insert(
        "timestamp".into(),
        chrono::Utc::now().timestamp_millis().into(),
    );
    env.insert("event".into(), event.into());
    env.insert("session".into(), session.into());
    if let Some(metadata) = metadata {
        env.insert("metadata".into(), metadata);
    }
    env.insert("me".into(), me.unwrap_or(Value::Null));
    env.insert("payload".into(), payload);
    env.insert("engine".into(), super::ENGINE.into());
    env.insert("environment".into(), super::environment_with(worker_id));
    Value::Object(env)
}

/// `session.status` payload (`WASessionStatusBody`): the last statuses
/// oldest first, as `(status, ms)`.
pub fn status_payload(
    name: &str,
    status: Status,
    history: &[(Status, i64)],
    data: Option<Value>,
) -> Value {
    json!({
        "name": name,
        "status": status.as_str(),
        "statuses": history
            .iter()
            .map(|(s, t)| json!({"status": s.as_str(), "timestamp": t}))
            .collect::<Vec<_>>(),
        "data": data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_filters_by_chat_kind() {
        let ignore = Ignore {
            status: true,
            groups: true,
            channels: false,
            broadcast: true,
        };
        assert!(ignore.chat("status@broadcast"));
        assert!(ignore.chat("1-2@g.us"));
        assert!(!ignore.chat("1@newsletter"));
        assert!(ignore.chat("123@broadcast"));
        assert!(!ignore.chat("1@s.whatsapp.net"));
    }

    #[test]
    fn config_parsing() {
        let config = json!({
            "webhooks": [{"url": "http://x", "events": ["message", "session.status"]}],
            "ignore": {"groups": true},
        });
        let (targets, ignore) = parse_config(
            &config,
            IgnoreDefaults {
                status: Some(true),
                groups: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(targets.len(), 1);
        assert!(targets[0].wants("session.status"));
        assert!(ignore.groups && ignore.status && !ignore.channels);

        assert!(parse_config(&json!({"webhooks": "bad"}), IgnoreDefaults::default()).is_err());
        assert_eq!(config_proxy(&json!({})).unwrap(), "");
        assert_eq!(
            config_proxy(
                &json!({"proxy": {"server": "localhost:3128", "username": "u", "password": "p"}})
            )
            .unwrap(),
            "http://u:p@localhost:3128"
        );
    }
}
