use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::Context;
use tokio::net::TcpListener;

use crate::{
    config::Config,
    device::{DeviceManager, DeviceOptions, presence::PresenceOptions},
    http::{self, AppState, Settings},
    storage::{Db, schedule::ScheduleStore},
    ui::{UiAsset, UiConfig},
    usecase::{
        blast::{self, BlastService},
        schedule::{ScheduleService, Worker, dispatch::DeviceBackend},
        send::SendSettings,
    },
    webhook::{Dispatcher, WebhookConfig},
};

/// Engine-level options every API mode (`gowa`, `waha`) needs. Each
/// mode builds it from its own config, since env var names differ per mode.
pub struct EngineOptions {
    /// Application database (`DB_URI`).
    pub db_uri: String,
    /// Zone for API timestamps (`APP_TIMEZONE`).
    pub timezone: chrono_tz::Tz,
    pub devices: DeviceOptions,
}

/// The WhatsApp side shared by all API modes: database, device slots, and
/// the presence pulse.
pub struct Engine {
    pub db: Db,
    pub devices: Arc<DeviceManager>,
}

impl Engine {
    pub async fn start(
        opts: EngineOptions,
        webhook: Dispatcher,
        observer: Option<crate::device::Observer>,
    ) -> anyhow::Result<Self> {
        crate::events::set_app_timezone(opts.timezone);
        if let Some(proxy) = &opts.devices.proxy {
            tracing::info!(proxy = %proxy.url(), "applied outbound proxy");
        }
        let db = Db::open(&opts.db_uri)?;
        let presence = opts.devices.presence.clone();
        let devices = DeviceManager::bootstrap(opts.devices, db.clone(), webhook, observer).await?;
        crate::device::presence::start_pulse(devices.clone(), presence);
        Ok(Self { db, devices })
    }

    /// Serves `app` on `addr` until Ctrl-C/SIGTERM, then runs `drain` and
    /// stops every device.
    pub async fn serve(
        self,
        app: axum::Router,
        addr: SocketAddr,
        drain: impl Future<Output = ()>,
    ) -> anyhow::Result<()> {
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind {addr}"))?;
        tracing::info!(%addr, "ruwa-gateway listening");

        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await?;

        drain.await;
        for device in self.devices.list().await {
            device.stop().await;
        }
        Ok(())
    }
}

/// `ruwa gowa`: the GOWA-compatible API.
pub async fn run(cfg: Config) -> anyhow::Result<()> {
    let credentials = cfg.validate()?;
    let proxy = match cfg.proxy()? {
        Some(url) => Some(Arc::new(crate::wa::proxy::Proxy::new(url)?)),
        None => None,
    };

    crate::usecase::send::set_exact_number(cfg.send_exact_number);
    let webhook = Dispatcher::new(WebhookConfig {
        urls: non_empty(&cfg.webhook),
        secret: cfg.webhook_secret.clone(),
        events: non_empty(&cfg.webhook_events),
        ignore_jids: non_empty(&cfg.webhook_ignore_jids),
        insecure_skip_verify: cfg.webhook_insecure_skip_verify,
        merge_global: cfg.webhook_device_merge_global,
        max_attempts: cfg.webhook_max_attempts,
        timeout: cfg.webhook_timeout,
        headers: crate::webhook::parse_header_pairs(&cfg.webhook_headers),
    })?;
    let engine = Engine::start(
        EngineOptions {
            db_uri: cfg.db_uri.clone(),
            timezone: cfg.timezone,
            devices: DeviceOptions {
                root: PathBuf::from("storages/devices"),
                qr_dir: PathBuf::from("statics/qrcode"),
                os: cfg.os.clone(),
                media_dir: PathBuf::from("statics/media"),
                auto_download_media: cfg.auto_download_media,
                ignore_status_media: cfg.ignore_status_media,
                all_device_receipts: cfg.webhook_all_device_receipts,
                auto_reject_call: cfg.auto_reject_call,
                auto_mark_read: cfg.auto_mark_read,
                auto_reply: cfg.auto_reply.clone(),
                presence: PresenceOptions {
                    on_connect: cfg.presence_on_connect.clone(),
                    pulse_enabled: cfg.presence_pulse_enabled,
                    pulse_interval: cfg.presence_pulse_interval,
                    pulse_duration: cfg.presence_pulse_duration,
                },
                proxy,
                include_outgoing: cfg.webhook_include_outgoing,
                include_raw: cfg.webhook_include_raw,
                create_default: true,
                restore_paired: true,
                full_history: cfg.full_history(),
                pacing: cfg.send_pacing()?,
            },
        },
        webhook,
        None,
    )
    .await?;
    let devices = engine.devices.clone();

    let ui = UiAsset::new(UiConfig {
        enabled: cfg.ui_enabled,
        auto_update: cfg.ui_auto_update,
        repo: cfg.ui_repo.clone(),
        asset_name: cfg.ui_asset_name.clone(),
        update_interval: cfg.ui_update_interval,
        github_token: cfg.ui_github_token.clone(),
        pinned_sha256: cfg.ui_asset_sha256.clone(),
        api_base: "https://api.github.com".into(),
        cache_dir: PathBuf::from("storages/ui"),
    });
    ui.start();

    let scheduler = ScheduleService::new(
        ScheduleStore::new(engine.db.clone()),
        PathBuf::from("storages/scheduled"),
    );
    Arc::new(Worker::new(
        scheduler.clone(),
        DeviceBackend {
            devices: devices.clone(),
            settings: SendSettings::GOWA,
        },
    ))
    .start();

    let blasts = BlastService::new(devices.clone(), PathBuf::from("storages/blasts"));
    let blast_worker = Arc::new(blast::Worker::new(
        blasts.clone(),
        blast::dispatch::DeviceBackend {
            devices: devices.clone(),
        },
    ));
    blast_worker.start().await?;

    let state = AppState {
        scheduler,
        blasts,
        call_logs: devices.call_logs().clone(),
        idempotency: crate::http::idempotency::IdempotencyCache::new(),
        voip: devices.voip().clone(),
        ui,
        credentials: Arc::new(credentials),
        devices,
        settings: Arc::new(Settings {
            os: cfg.os.clone(),
            base_path: cfg.normalized_base_path(),
            cors_allowed_origins: cfg.cors_allowed_origins.clone(),
            trusted_origins: cfg.trusted_origins.clone(),
            trusted_proxies: cfg.trusted_proxies()?,
            statics_require_auth: cfg.statics_require_auth,
            voip_enabled: cfg.voip_enabled,
        }),
    };
    let app = http::router(state);
    let addr = SocketAddr::new(cfg.host, cfg.port);
    engine
        .serve(app, addr, async move { blast_worker.stop().await })
        .await
}

/// Resolves on Ctrl-C or, on unix, SIGTERM (what `docker stop` and systemd
/// send), so devices are stopped cleanly instead of being killed.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down");
}

fn non_empty(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .collect()
}
