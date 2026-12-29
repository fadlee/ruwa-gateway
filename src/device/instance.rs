//! One device slot: its whatsapp-rust `Bot`, pairing state, and identity.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as StdMutex, RwLock as StdRwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::sync::{Mutex, watch};

use super::{
    DeviceManager,
    pacing::{Hold, Refusal, SendPacing, Sender},
    processor::{Handled, Job, JobKind, Relay},
};
use crate::events::IncomingMessage;
use crate::storage::{
    blast::BlastStore,
    chat::ChatStore,
    registry::{DeviceRecord, DeviceWebhook, Registry},
};
use crate::wa::sdk::{
    self,
    pair_code::PairCodeOptions,
    prelude::{Bot, BotHandle, Client, SqliteStore},
    wacore::store::DevicePropsOverride,
};

const SESSION_DB: &str = "session.db";
const STORE_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct QrCode {
    pub code: String,
    pub timeout: Duration,
}

#[derive(Debug, Clone)]
pub enum PairCode {
    Code(String),
    Error(String),
}

pub struct DeviceInstance {
    id: String,
    dir: PathBuf,
    created_at: i64,
    registry: Registry,
    chats: ChatStore,
    blasts: BlastStore,
    webhook: StdRwLock<DeviceWebhook>,
    proxy_url: StdRwLock<String>,
    api_key: StdRwLock<(String, Vec<String>)>,
    /// Per-slot full history request (WAHA `config.noweb.store.fullSync`);
    /// `None` falls back to the manager option (`WHATSAPP_FULL_HISTORY_*`).
    full_history: StdRwLock<Option<super::FullHistory>>,
    handle: Mutex<Option<BotHandle>>,
    client: StdRwLock<Option<Arc<Client>>>,
    jid: StdRwLock<Option<String>>,
    /// Last paired account and when it was first paired (send pacing age).
    paired: StdRwLock<(String, i64)>,
    /// `WHATSAPP_SEND_PACING_*`, shared by all slots; `None` when off.
    pacing: Option<Arc<SendPacing>>,
    /// GOWA `isBusiness`: captured when the account pairs, kept across restarts.
    is_business: AtomicBool,
    pub qr: watch::Sender<Option<QrCode>>,
    pub pair: watch::Sender<Option<PairCode>>,
    /// Set while this process logs the slot out, so the resulting
    /// `LoggedOut` event is not reported as a remote logout.
    pub(crate) local_logout: AtomicBool,
    /// Serialises login/logout/reconnect (GOWA `lockLogin`).
    pub login_lock: Mutex<()>,
    /// A group-name queue (`backfill`) is running for this device.
    pub(super) group_names_running: AtomicBool,
    /// A contact replay (`backfill`) is running for this device.
    pub(super) contacts_resyncing: AtomicBool,
    /// Groups already seen in this process; the first sighting kicks the queue.
    pub(super) seen_groups: StdMutex<HashSet<String>>,
    /// Incoming messages already forwarded, to drop their second copies.
    pub(super) handled: StdMutex<Handled>,
    /// Server verdicts for recently sent messages.
    pub acks: super::acks::AckBook,
    /// Newsletter live-updates subscriptions (in memory).
    pub live_updates: super::live_updates::LiveUpdates,
    /// Processor queue for API-sent messages; set only with
    /// `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`.
    outbox: Option<tokio::sync::mpsc::UnboundedSender<Job>>,
    observer: Option<super::Observer>,
    me: std::sync::Weak<DeviceInstance>,
}

impl DeviceInstance {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        record: &DeviceRecord,
        dir: PathBuf,
        registry: Registry,
        chats: ChatStore,
        blasts: BlastStore,
        outbox: Option<tokio::sync::mpsc::UnboundedSender<Job>>,
        observer: Option<super::Observer>,
        pacing: Option<Arc<SendPacing>>,
        me: std::sync::Weak<DeviceInstance>,
    ) -> Self {
        let jid = Some(record.jid.clone()).filter(|j| !j.is_empty());
        Self {
            id: record.device_id.clone(),
            dir,
            created_at: record.created_at,
            registry,
            chats,
            blasts,
            webhook: StdRwLock::new(record.webhook()),
            proxy_url: StdRwLock::new(record.proxy_url.clone()),
            api_key: StdRwLock::new((
                record.api_key_hash.clone(),
                serde_json::from_str(&record.api_key_scopes).unwrap_or_default(),
            )),
            full_history: StdRwLock::new(None),
            handle: Mutex::new(None),
            client: StdRwLock::new(None),
            is_business: AtomicBool::new(record.is_business),
            jid: StdRwLock::new(jid),
            paired: StdRwLock::new((record.last_paired_jid.clone(), record.paired_at)),
            pacing,
            qr: watch::channel(None).0,
            pair: watch::channel(None).0,
            local_logout: AtomicBool::new(false),
            login_lock: Mutex::new(()),
            group_names_running: AtomicBool::new(false),
            contacts_resyncing: AtomicBool::new(false),
            seen_groups: StdMutex::new(HashSet::new()),
            handled: Default::default(),
            acks: Default::default(),
            live_updates: Default::default(),
            outbox,
            observer,
            me,
        }
    }

    /// Report to the observer, if any.
    pub(super) fn notify(&self, what: super::Observed) {
        if let (Some(tx), Some(device)) = (&self.observer, self.me.upgrade()) {
            let _ = tx.send(super::Observation { device, what });
        }
    }

    /// Whether the bot is running (pairing, connecting, or connected).
    pub async fn is_running(&self) -> bool {
        self.handle.lock().await.is_some()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Unix seconds.
    pub fn created_at(&self) -> i64 {
        self.created_at
    }

    pub fn webhook(&self) -> DeviceWebhook {
        self.webhook.read().expect("webhook lock").clone()
    }

    pub async fn set_webhook(&self, hook: DeviceWebhook) -> anyhow::Result<()> {
        self.registry
            .set_webhook(&self.id, hook.clone(), super::now())
            .await?;
        *self.webhook.write().expect("webhook lock") = hook;
        Ok(())
    }

    pub fn proxy_url(&self) -> String {
        self.proxy_url.read().expect("proxy lock").clone()
    }

    pub fn has_api_key(&self) -> bool {
        !self.api_key.read().expect("api key lock").0.is_empty()
    }

    pub fn api_key_hash(&self) -> String {
        self.api_key.read().expect("api key lock").0.clone()
    }

    pub fn api_key_scopes(&self) -> Vec<String> {
        self.api_key.read().expect("api key lock").1.clone()
    }

    pub async fn set_api_key(&self, hash: &str, scopes: Vec<String>) -> anyhow::Result<()> {
        self.registry
            .set_api_key(&self.id, hash, &scopes, super::now())
            .await?;
        *self.api_key.write().expect("api key lock") = (hash.to_owned(), scopes);
        Ok(())
    }

    pub async fn clear_api_key(&self) -> anyhow::Result<()> {
        self.registry.clear_api_key(&self.id, super::now()).await?;
        *self.api_key.write().expect("api key lock") = (String::new(), Vec::new());
        Ok(())
    }

    pub async fn set_proxy(&self, proxy_url: &str) -> anyhow::Result<()> {
        self.registry
            .set_proxy(&self.id, proxy_url, super::now())
            .await?;
        *self.proxy_url.write().expect("proxy lock") = proxy_url.to_owned();
        Ok(())
    }

    /// Ask for the full history when this slot pairs next, regardless of
    /// the manager option; `None` restores the manager option.
    pub fn set_full_history(&self, full: Option<super::FullHistory>) {
        *self.full_history.write().expect("full history lock") = full;
    }

    /// The full history request used when this slot pairs.
    pub fn full_history(&self, manager: &DeviceManager) -> Option<super::FullHistory> {
        self.full_history
            .read()
            .expect("full history lock")
            .or(manager.options().full_history)
    }

    /// Account JID (`628...@s.whatsapp.net`), once paired.
    pub fn jid(&self) -> Option<String> {
        self.jid.read().expect("jid lock").clone()
    }

    /// Paired on disk (may still be disconnected).
    pub fn has_session(&self) -> bool {
        self.jid().is_some()
    }

    pub fn client(&self) -> Option<Arc<Client>> {
        self.client.read().expect("client lock").clone()
    }

    pub fn is_connected(&self) -> bool {
        self.client().is_some_and(|c| c.is_socket_connected())
    }

    pub fn is_logged_in(&self) -> bool {
        self.client().is_some_and(|c| c.is_logged_in())
    }

    /// GOWA `FetchDevices` display name: push name, else phone number.
    pub fn display_name(&self) -> String {
        let push = self.client().map(|c| c.push_name()).unwrap_or_default();
        if !push.is_empty() {
            return push;
        }
        self.jid()
            .map(|j| j.split('@').next().unwrap_or_default().to_owned())
            .unwrap_or_default()
    }

    /// Record the paired account (or clear it) in memory and the registry.
    /// GOWA v10.6.0 `is_business`: a paired business account.
    pub fn is_business(&self) -> bool {
        self.is_business.load(Ordering::SeqCst)
    }

    pub(super) async fn set_business(&self, is_business: bool) {
        self.is_business.store(is_business, Ordering::SeqCst);
        if let Err(error) = self.registry.set_business(&self.id, is_business).await {
            tracing::warn!(device = %self.id, %error, "could not persist business flag");
        }
    }

    pub(super) async fn set_jid(&self, jid: Option<String>) {
        if jid.is_none() {
            self.set_business(false).await;
        }
        let now = super::now();
        if let Some(jid) = &jid {
            let mut paired = self.paired.write().expect("paired lock");
            if paired.0 != *jid {
                *paired = (jid.clone(), now);
            }
        }
        *self.jid.write().expect("jid lock") = jid.clone();
        let name = if jid.is_some() {
            self.display_name()
        } else {
            String::new()
        };
        if let Err(error) = self
            .registry
            .set_identity(&self.id, jid.as_deref().unwrap_or_default(), &name, now)
            .await
        {
            tracing::warn!(device = %self.id, %error, "could not persist device identity");
        }
    }

    /// Admit a send under this account's allowance, right before dispatch.
    /// `None` when pacing is off.
    pub(crate) async fn reserve_send(
        &self,
        client: &Client,
        recipient: &sdk::Jid,
        pinned: Option<&str>,
    ) -> Result<Option<Hold>, Refusal> {
        let Some(pacing) = &self.pacing else {
            return Ok(None);
        };
        let jid = self
            .jid()
            .ok_or_else(|| anyhow::anyhow!("device context is required"))?;
        let paired_at = self.paired.read().expect("paired lock").1;
        let sender = Sender {
            chats: &self.chats,
            jid: &jid,
            paired_at,
            aliases: client,
        };
        pacing.reserve(sender, recipient, pinned).await.map(Some)
    }

    pub fn chats(&self) -> &ChatStore {
        &self.chats
    }

    pub fn blasts(&self) -> &BlastStore {
        &self.blasts
    }

    /// Chat-storage partition key (GOWA `deviceIDFromContext`): the account
    /// JID once paired, else the slot id.
    pub fn storage_partition(&self) -> String {
        self.jid().unwrap_or_else(|| self.id.clone())
    }

    /// Open the store and spawn the bot. With `pair` set, the bot links by
    /// phone-number code instead of QR.
    pub async fn start(
        self: &Arc<Self>,
        manager: &DeviceManager,
        pair: Option<PairCodeOptions>,
    ) -> anyhow::Result<()> {
        self.stop().await;
        std::fs::create_dir_all(&self.dir)?;
        let db = self.dir.join(SESSION_DB);
        let store = SqliteStore::open(&db.to_string_lossy()).await?;

        let mut builder = Bot::builder()
            .with_backend(store)
            .with_device_props(device_props(
                &manager.options().os,
                self.full_history(manager),
            ))
            .with_event_handler(Relay::new(Arc::downgrade(self), manager.event_sender()));
        if let Some(options) = pair {
            builder = builder.with_pair_code(options);
        }
        let device_proxy = self.proxy_url();
        let effective_proxy = if !device_proxy.is_empty() {
            let parsed = crate::wa::proxy::ProxyUrl::parse(&device_proxy)
                .map_err(|e| anyhow::anyhow!("device {} proxy: {e}", self.id))?;
            Some(Arc::new(crate::wa::proxy::Proxy::new(parsed)?))
        } else {
            manager.options().proxy.clone()
        };
        if let Some(proxy) = &effective_proxy {
            builder = builder
                .with_transport_factory(proxy.transport())
                .with_http_client_arc(proxy.http_client());
        }
        let bot = builder.build().await?;
        let handle = bot.spawn();
        *self.client.write().expect("client lock") = Some(handle.client());
        *self.handle.lock().await = Some(handle);
        tracing::info!(device = %self.id, "bot started");
        self.notify(super::Observed::Started);
        Ok(())
    }

    /// Gracefully stop the bot, if running, and wait for the store to close.
    pub async fn stop(&self) {
        let handle = self.handle.lock().await.take();
        let client = self.client.write().expect("client lock").take();
        let Some(handle) = handle else { return };
        let release = client.as_ref().map(|c| c.store_release());
        drop(client);
        let _ = handle.shutdown().await;
        if let Some(release) = release
            && tokio::time::timeout(STORE_RELEASE_TIMEOUT, release.wait())
                .await
                .is_err()
        {
            tracing::warn!(device = %self.id, "store not released before timeout");
        }
        tracing::info!(device = %self.id, "bot stopped");
        self.notify(super::Observed::Stopped);
    }

    /// Stop the bot and delete the session, keeping the slot (GOWA
    /// `LogoutDeviceKeepSlot`).
    pub async fn wipe_session(&self) {
        self.live_updates.stop_all();
        self.stop().await;
        remove_session_files(&self.dir.join(SESSION_DB));
        super::backfill::clear_contacts_marker(&self.dir);
        self.seen_groups.lock().expect("seen groups lock").clear();
        self.handled.lock().expect("handled messages lock").clear();
        self.set_jid(None).await;
        self.qr.send_replace(None);
        self.pair.send_replace(None);
    }

    /// Log out on the server, then wipe local state.
    pub async fn logout(&self) {
        self.local_logout.store(true, Ordering::SeqCst);
        if let Some(client) = self.client() {
            let _ = client.logout().await;
        }
        self.wipe_session().await;
        self.local_logout.store(false, Ordering::SeqCst);
    }

    pub(super) fn job(self: &Arc<Self>, event: Arc<sdk::prelude::Event>) -> Job {
        Job {
            device: self.clone(),
            kind: JobKind::Event(event),
        }
    }

    /// Whether API-sent messages go to the `message` webhook.
    pub fn reports_sent(&self) -> bool {
        self.outbox.is_some()
    }

    /// Queue an API-sent message for the `message` webhook
    /// (`WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`); a no-op when it is off.
    pub fn report_sent(&self, message: IncomingMessage) {
        if let (Some(tx), Some(device)) = (&self.outbox, self.me.upgrade()) {
            let _ = tx.send(Job {
                device,
                kind: JobKind::Sent(Box::new(message)),
            });
        }
    }
}

fn remove_session_files(db: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut path = db.as_os_str().to_owned();
        path.push(suffix);
        let _ = std::fs::remove_file(path);
    }
}

/// Device properties sent when a slot pairs: the linked-device name, plus
/// GOWA's full history request (`applyFullHistorySyncProps`) when enabled.
/// The SDK's default `HistorySyncConfig` capability flags are kept.
pub(crate) fn device_props(
    os: &str,
    full_history: Option<super::FullHistory>,
) -> DevicePropsOverride {
    let props = DevicePropsOverride::new().with_os(os.to_owned());
    let Some(full) = full_history else {
        return props;
    };
    let mut sync = crate::wa::sdk::wacore::store::device::default_history_sync_config();
    sync.full_sync_days_limit = Some(full.days);
    sync.full_sync_size_mb_limit = Some(full.size_mb);
    props
        .with_platform_type(crate::wa::proto::device_props::PlatformType::DESKTOP)
        .with_require_full_sync(true)
        .with_history_sync_config(sync)
}

#[cfg(test)]
mod device_props_tests {
    use super::*;
    use crate::wa::proto::device_props::PlatformType;

    #[test]
    fn recent_history_only_sets_the_name() {
        let p = device_props("Chrome", None);
        assert_eq!(p.os.as_deref(), Some("Chrome"));
        assert!(p.platform_type.is_none());
        assert!(p.require_full_sync.is_none());
        assert!(p.history_sync_config.is_none());
    }

    #[test]
    fn full_history_pairs_as_desktop_with_limits() {
        let p = device_props(
            "Chrome",
            Some(super::super::FullHistory {
                days: 3650,
                size_mb: 10240,
            }),
        );
        assert_eq!(p.os.as_deref(), Some("Chrome"));
        assert_eq!(p.platform_type, Some(PlatformType::DESKTOP));
        assert_eq!(p.require_full_sync, Some(true));
        let sync = p.history_sync_config.expect("history sync config");
        assert_eq!(sync.full_sync_days_limit, Some(3650));
        assert_eq!(sync.full_sync_size_mb_limit, Some(10240));
        // The SDK defaults (capability flags) are kept.
        assert_eq!(sync.inline_initial_payload_in_e2_ee_msg, Some(true));
        assert_eq!(sync.support_group_history, Some(true));
    }
}
