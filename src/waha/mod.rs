//! `ruwa waha`: a WAHA-compatible API (`docs/upstream/waha/`) over the same
//! engine as `ruwa gowa`. Sessions are device slots (session name = device
//! id), so switching modes keeps every login.

pub mod auth;
pub mod cache;
pub mod channels;
pub mod config;
#[cfg(test)]
mod contract_tests;
pub mod error;
pub mod events;
pub mod groups;
pub mod ids;
pub mod labels;
pub mod message;
pub mod polls;
pub mod presence;
pub mod proxy;
pub mod restrictions;
pub mod routes;
pub mod rsvp;
pub mod session;
pub mod webhook;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use serde_json::{Value, json};

use crate::{
    device::{DeviceOptions, presence::PresenceOptions},
    server::{Engine, EngineOptions},
    storage::waha_session::WahaSessionStore,
    webhook::Dispatcher,
};
use config::{ApiKey, WahaConfig};
use session::{IgnoreDefaults, Settings, Waha};

/// The WAHA release this mode follows.
pub const WAHA_VERSION: &str = "2026.11.1";
/// WAHA engine name reported to clients: GOWS is whatsmeow-based, the
/// closest to whatsapp-rust.
pub const ENGINE: &str = "GOWS";

/// `WAHAEnvironment` (`/api/version`, webhook `environment`).
pub fn environment() -> Value {
    environment_with(std::env::var("WAHA_WORKER_ID").ok().as_deref())
}

pub fn environment_with(worker_id: Option<&str>) -> Value {
    json!({
        "version": WAHA_VERSION,
        "engine": ENGINE,
        "tier": "CORE",
        "browser": Value::Null,
        "platform": format!("{}/{}", platform_os(), platform_arch()),
        "worker": {"id": worker_id},
    })
}

/// Node's `process.platform` names.
fn platform_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// Node's `process.arch` names.
fn platform_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "powerpc64" => "ppc64",
        other => other,
    }
}

/// A ULID (Crockford base32, upper case): 48-bit ms time + 80 random bits.
pub fn ulid() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let time = chrono::Utc::now().timestamp_millis().max(0) as u128 & ((1 << 48) - 1);
    let random = uuid::Uuid::new_v4().as_u128() & ((1 << 80) - 1);
    let mut value = (time << 80) | random;
    let mut out = [0u8; 26];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8(out.to_vec()).expect("ascii")
}

/// Global webhook from `WHATSAPP_HOOK_*`, when both URL and events are set.
fn global_webhook(cfg: &WahaConfig) -> anyhow::Result<Option<webhook::Target>> {
    let policy = cfg.retry_policy().map_err(anyhow::Error::msg)?;
    let headers =
        webhook::parse_custom_headers(&cfg.hook_custom_headers).map_err(anyhow::Error::msg)?;
    let config = webhook::WebhookConfig {
        url: cfg.hook_url.clone(),
        events: cfg.hook_events.clone(),
        hmac: (!cfg.hook_hmac_key.is_empty()).then(|| webhook::HmacConfig {
            key: Some(cfg.hook_hmac_key.clone()),
        }),
        retries: Some(webhook::RetriesConfig {
            delay_seconds: cfg.hook_retries_delay_seconds,
            attempts: cfg.hook_retries_attempts,
            policy: None,
        }),
        custom_headers: (!headers.is_empty()).then_some(headers),
    };
    Ok(webhook::Target::from_config(&config).map(|mut t| {
        t.policy = policy;
        t
    }))
}

/// `ruwa waha`.
pub async fn run(cfg: WahaConfig) -> anyhow::Result<()> {
    routes::server::mark_started();
    let proxy = match cfg.proxy().map_err(anyhow::Error::msg)? {
        Some(url) => Some(Arc::new(crate::wa::proxy::Proxy::new(url)?)),
        None => None,
    };
    let global = global_webhook(&cfg)?;
    let (key, generated) = cfg.api_key();
    match &key {
        ApiKey::None => {
            tracing::warn!("WAHA_NO_API_KEY is set: the API is open to anyone who can reach it")
        }
        ApiKey::Plain(k) if generated => tracing::warn!(
            api_key = %k,
            "no secure WAHA_API_KEY set; generated one for this run (set WAHA_API_KEY to keep it)"
        ),
        _ => {}
    }

    let (observer, observations) = tokio::sync::mpsc::unbounded_channel();
    let engine = Engine::start(
        EngineOptions {
            db_uri: cfg.db_uri.clone(),
            timezone: chrono_tz::UTC,
            devices: DeviceOptions {
                root: PathBuf::from("storages/devices"),
                qr_dir: PathBuf::from("statics/qrcode"),
                os: cfg.client_device_name.clone(),
                media_dir: PathBuf::from("statics/media"),
                auto_download_media: false,
                ignore_status_media: false,
                all_device_receipts: true,
                auto_reject_call: false,
                auto_mark_read: false,
                auto_reply: String::new(),
                presence: PresenceOptions::default(),
                proxy,
                include_outgoing: true,
                include_raw: false,
                create_default: false,
                restore_paired: false,
                full_history: None,
                pacing: None,
            },
        },
        Dispatcher::disabled()?,
        Some(observer),
    )
    .await?;

    let files_dir = PathBuf::from(&cfg.files_folder);
    std::fs::create_dir_all(&files_dir)?;
    let settings = Settings {
        base_url: cfg.base_url(),
        files_dir: files_dir.clone(),
        files_lifetime: cfg.files_lifetime(),
        download_media: cfg.download_media(),
        global_webhook: global,
        ignore: IgnoreDefaults {
            status: cfg.ignore_status,
            groups: cfg.ignore_groups,
            channels: cfg.ignore_channels,
            broadcast: cfg.ignore_broadcast,
        },
        worker_id: cfg.worker_id.clone(),
        env_proxy: cfg.env_proxy(),
    };
    let waha = Waha::load(
        engine.devices.clone(),
        WahaSessionStore::new(engine.db.clone()),
        settings,
    )
    .await?;
    tokio::spawn(events::run(waha.clone(), observations));
    if let Some(lifetime) = cfg.files_lifetime() {
        routes::files::start_cleanup(files_dir, lifetime);
    }
    waha.autostart(cfg.restart_all_sessions, &cfg.start_session)
        .await;

    let auth = auth::Auth {
        key,
        excluded: cfg.excluded_paths(),
    };
    let app = routes::router(waha, auth);
    engine
        .serve(
            app,
            SocketAddr::new(cfg.host, cfg.effective_port()),
            std::future::ready(()),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ulid_shape() {
        let a = ulid();
        assert_eq!(a.len(), 26);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, ulid());
    }

    #[test]
    fn environment_shape() {
        let env = environment_with(Some("w1"));
        assert_eq!(env["version"], WAHA_VERSION);
        assert_eq!(env["engine"], "GOWS");
        assert_eq!(env["tier"], "CORE");
        assert_eq!(env["worker"]["id"], "w1");
        assert!(env["browser"].is_null());
    }
}
