//! CLI flags and env vars. Names mirror GOWA (`src/cmd/root.go`) so existing
//! `.env` files keep working. See docs/SPEC.md §7.

use std::net::IpAddr;

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "ruwa-gateway",
    version,
    about = "WhatsApp REST API compatible with GOWA and WAHA"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the GOWA-compatible API server (`rest`, the pre-0.2 name, is
    /// still accepted).
    #[command(alias = "rest")]
    Gowa(Box<Config>),
    /// Run the WAHA-compatible API server.
    Waha(Box<crate::waha::config::WahaConfig>),
    /// Print the version.
    Version,
}

#[derive(Debug, Clone, Args)]
pub struct Config {
    #[arg(short = 'p', long, env = "APP_PORT", default_value_t = 3000)]
    pub port: u16,

    #[arg(short = 'H', long, env = "APP_HOST", default_value = "0.0.0.0")]
    pub host: IpAddr,

    #[arg(short = 'd', long, env = "APP_DEBUG", default_value_t = false, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub debug: bool,

    /// Name shown as the linked device on the phone.
    #[arg(long, env = "APP_OS", default_value = "Chrome")]
    pub os: String,

    /// Comma-separated `user:pass` pairs.
    #[arg(
        short = 'b',
        long = "basic-auth",
        env = "APP_BASIC_AUTH",
        value_delimiter = ','
    )]
    pub basic_auth: Vec<String>,

    /// Pair as Desktop and request the FULL message history from the phone
    /// (new pairings only).
    #[arg(
        long = "full-history-sync",
        env = "WHATSAPP_FULL_HISTORY_SYNC",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub full_history_sync: bool,

    /// Days of history requested when full history sync is on (at least 1).
    #[arg(
        long = "full-history-days",
        env = "WHATSAPP_FULL_HISTORY_DAYS",
        default_value_t = 3650,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub full_history_days: u32,

    /// Size (MB) of history requested when full history sync is on (at least 1).
    #[arg(
        long = "full-history-size-mb",
        env = "WHATSAPP_FULL_HISTORY_SIZE_MB",
        default_value_t = 10240,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub full_history_size_mb: u32,

    /// Allow starting without basic auth on a non-loopback bind.
    #[arg(long, env = "APP_ALLOW_UNAUTHENTICATED", default_value_t = false, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub allow_unauthenticated: bool,

    /// Require `APP_BASIC_AUTH` for QR codes and media served under `/statics`.
    #[arg(
        long = "statics-require-auth",
        env = "APP_STATICS_REQUIRE_AUTH",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub statics_require_auth: bool,

    #[arg(long = "base-path", env = "APP_BASE_PATH", default_value = "")]
    pub base_path: String,

    #[arg(
        long = "cors-allowed-origins",
        env = "APP_CORS_ALLOWED_ORIGINS",
        value_delimiter = ','
    )]
    pub cors_allowed_origins: Vec<String>,

    /// Browser origins allowed to perform state-changing requests, besides
    /// the request's own host and specific `APP_CORS_ALLOWED_ORIGINS`.
    #[arg(
        long = "trusted-origins",
        env = "APP_TRUSTED_ORIGINS",
        value_delimiter = ','
    )]
    pub trusted_origins: Vec<String>,

    /// Reverse proxies (IPs or CIDRs) whose `X-Forwarded-Proto`/`-Host`
    /// headers are honoured when building public URLs (`qr_link`,
    /// `file_url`). Empty trusts no one, like GOWA/Fiber.
    #[arg(
        long = "trusted-proxies",
        env = "APP_TRUSTED_PROXIES",
        value_delimiter = ','
    )]
    pub trusted_proxies: Vec<String>,

    #[arg(short = 'w', long, env = "WHATSAPP_WEBHOOK", value_delimiter = ',')]
    pub webhook: Vec<String>,

    #[arg(
        long = "webhook-secret",
        env = "WHATSAPP_WEBHOOK_SECRET",
        default_value = "secret"
    )]
    pub webhook_secret: String,

    #[arg(
        long = "webhook-events",
        env = "WHATSAPP_WEBHOOK_EVENTS",
        value_delimiter = ','
    )]
    pub webhook_events: Vec<String>,

    #[arg(
        long = "webhook-ignore-jids",
        env = "WHATSAPP_WEBHOOK_IGNORE_JIDS",
        value_delimiter = ','
    )]
    pub webhook_ignore_jids: Vec<String>,

    /// Also send `message` webhooks for messages sent through this API
    /// (WhatsApp only echoes messages sent from the phone).
    #[arg(
        long = "webhook-include-outgoing",
        env = "WHATSAPP_WEBHOOK_INCLUDE_OUTGOING",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub webhook_include_outgoing: bool,

    /// Add whatsmeow-shaped message info and the protojson message as `raw`
    /// to `message`, `message.reaction|revoked|edited` webhooks (may carry
    /// media keys, URLs and message secrets).
    #[arg(
        long = "webhook-include-raw",
        env = "WHATSAPP_WEBHOOK_INCLUDE_RAW",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub webhook_include_raw: bool,

    /// Deliver events of a device that has its own webhook to the global
    /// `WHATSAPP_WEBHOOK` URLs too (default: the device webhook replaces them).
    #[arg(
        long = "webhook-device-merge-global",
        env = "WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub webhook_device_merge_global: bool,

    /// Forward delivery receipts from every linked device of a contact, not
    /// only the primary one (read/played always pass).
    #[arg(
        long = "webhook-all-device-receipts",
        env = "WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub webhook_all_device_receipts: bool,

    /// Outbound proxy for the WhatsApp socket and media transfers
    /// (`socks5://user:pass@host:1080`, `http://host:8080`, `https://...`).
    #[arg(
        long = "whatsapp-proxy",
        env = "WHATSAPP_PROXY",
        default_value = "",
        value_parser = parse_proxy
    )]
    pub whatsapp_proxy: ProxySetting,

    /// IANA zone for chat, message and newsletter timestamps in REST
    /// responses. Storage and webhooks stay UTC.
    #[arg(
        long = "timezone",
        env = "APP_TIMEZONE",
        default_value = "UTC",
        value_parser = parse_timezone
    )]
    pub timezone: chrono_tz::Tz,

    #[arg(
        long = "webhook-insecure-skip-verify",
        env = "WHATSAPP_WEBHOOK_INSECURE_SKIP_VERIFY",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub webhook_insecure_skip_verify: bool,

    /// Maximum webhook delivery attempts per URL (1–20, default 5).
    #[arg(
        long = "webhook-max-attempts",
        env = "WHATSAPP_WEBHOOK_MAX_ATTEMPTS",
        default_value_t = 5
    )]
    pub webhook_max_attempts: u32,

    /// Per-attempt HTTP timeout for webhook delivery (Go duration).
    #[arg(
        long = "webhook-timeout",
        env = "WHATSAPP_WEBHOOK_TIMEOUT",
        default_value = "10s",
        value_parser = parse_go_duration
    )]
    pub webhook_timeout: std::time::Duration,

    /// Comma-separated `Name: Value` headers sent to global `WHATSAPP_WEBHOOK` URLs.
    #[arg(
        long = "webhook-headers",
        env = "WHATSAPP_WEBHOOK_HEADERS",
        value_delimiter = ','
    )]
    pub webhook_headers: Vec<String>,

    /// Presence to send on connect: `available`, `unavailable` or `none`.
    #[arg(
        long = "presence-on-connect",
        env = "WHATSAPP_PRESENCE_ON_CONNECT",
        default_value = "unavailable"
    )]
    pub presence_on_connect: String,

    #[arg(
        long = "presence-pulse-enabled",
        env = "WHATSAPP_PRESENCE_PULSE_ENABLED",
        default_value_t = true,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub presence_pulse_enabled: bool,

    /// How often a device is marked available (Go duration, e.g. `24h`).
    #[arg(
        long = "presence-pulse-interval",
        env = "WHATSAPP_PRESENCE_PULSE_INTERVAL",
        default_value = "24h",
        value_parser = parse_go_duration
    )]
    pub presence_pulse_interval: std::time::Duration,

    /// How long a pulse keeps the device available.
    #[arg(
        long = "presence-pulse-duration",
        env = "WHATSAPP_PRESENCE_PULSE_DURATION",
        default_value = "5m",
        value_parser = parse_go_duration
    )]
    pub presence_pulse_duration: std::time::Duration,

    /// Limit daily sends and new conversations per paired account.
    #[arg(
        long = "send-pacing-enabled",
        env = "WHATSAPP_SEND_PACING_ENABLED",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub send_pacing_enabled: bool,

    /// Sends allowed in any rolling 60-second window per account; 0 = disabled.
    #[arg(
        long = "send-pacing-per-minute",
        env = "WHATSAPP_SEND_PACING_PER_MINUTE",
        default_value_t = 0
    )]
    pub send_pacing_per_minute: usize,

    /// Use only the exact phone number supplied in sends, mentions, and group participants.
    #[arg(
        long = "send-exact-number",
        env = "WHATSAPP_SEND_EXACT_NUMBER",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub send_exact_number: bool,

    /// Sends per UTC day since pairing, the last entry repeating (e.g.
    /// `20,40,80,160`). Required when pacing is enabled.
    #[arg(
        long = "send-pacing-daily-limits",
        env = "WHATSAPP_SEND_PACING_DAILY_LIMITS",
        default_value = ""
    )]
    pub send_pacing_daily_limits: String,

    /// New direct conversations per UTC day, same format; 0 = no cap.
    #[arg(
        long = "send-pacing-new-chat-limits",
        env = "WHATSAPP_SEND_PACING_NEW_CHAT_LIMITS",
        default_value = ""
    )]
    pub send_pacing_new_chat_limits: String,

    /// GOWA spells the flag `--autoreply`; `--auto-reply` (v0.2.0) stays accepted.
    #[arg(
        long = "autoreply",
        alias = "auto-reply",
        env = "WHATSAPP_AUTO_REPLY",
        default_value = ""
    )]
    pub auto_reply: String,

    #[arg(
        long = "auto-mark-read",
        env = "WHATSAPP_AUTO_MARK_READ",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub auto_mark_read: bool,

    #[arg(
        long = "auto-reject-call",
        env = "WHATSAPP_AUTO_REJECT_CALL",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub auto_reject_call: bool,

    /// Enable experimental 1:1 WhatsApp voice calls (native VoIP).
    #[arg(
        long = "voip-enabled",
        env = "WHATSAPP_VOIP_ENABLED",
        default_value_t = false,
        action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true"
    )]
    pub voip_enabled: bool,

    /// Accepted for GOWA `.env` compatibility (ignored: VoIP is compiled natively).
    #[arg(
        long = "voip-plugin-path",
        env = "WHATSAPP_VOIP_PLUGIN_PATH",
        default_value = ""
    )]
    pub voip_plugin_path: String,

    #[arg(long = "auto-download-media", env = "WHATSAPP_AUTO_DOWNLOAD_MEDIA", default_value_t = true, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub auto_download_media: bool,

    /// Skip auto-download for status (`status@broadcast`) media.
    #[arg(long = "ignore-status-media", env = "WHATSAPP_IGNORE_STATUS_MEDIA", default_value_t = false, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub ignore_status_media: bool,

    #[arg(long = "ui-enabled", env = "APP_UI_ENABLED", default_value_t = true, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub ui_enabled: bool,

    #[arg(long = "ui-auto-update", env = "APP_UI_AUTO_UPDATE", default_value_t = true, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    pub ui_auto_update: bool,

    #[arg(
        long = "ui-repo",
        env = "APP_UI_REPO",
        default_value = "aldinokemal/gowa-ui"
    )]
    pub ui_repo: String,

    #[arg(
        long = "ui-asset-name",
        env = "APP_UI_ASSET_NAME",
        default_value = "gowa-ui.html"
    )]
    pub ui_asset_name: String,

    /// How often the dashboard release is re-checked (Go duration, jittered ±10%).
    #[arg(
        long = "ui-update-interval",
        env = "APP_UI_UPDATE_INTERVAL",
        default_value = "3h",
        value_parser = parse_go_duration
    )]
    pub ui_update_interval: std::time::Duration,

    /// Optional token for the GitHub API calls (rate limits, private mirrors).
    #[arg(
        long = "ui-github-token",
        env = "APP_UI_GITHUB_TOKEN",
        default_value = ""
    )]
    pub ui_github_token: String,

    /// Optional supply-chain pin: refuse any dashboard whose SHA-256 differs
    /// (hex; each gowa-ui release ships a `gowa-ui.html.sha256` asset).
    #[arg(
        long = "ui-asset-sha256",
        env = "APP_UI_ASSET_SHA256",
        default_value = "",
        value_parser = parse_sha256_pin
    )]
    pub ui_asset_sha256: String,

    /// Only SQLite is supported in v1.
    #[arg(
        long = "db-uri",
        env = "DB_URI",
        default_value = "file:storages/ruwa.db"
    )]
    pub db_uri: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub user: String,
    pub pass: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("invalid APP_BASIC_AUTH entry {0:?}: expected user:pass")]
    InvalidBasicAuth(String),
    #[error(
        "APP_BASIC_AUTH is empty while binding to non-loopback host {0}; set APP_BASIC_AUTH or APP_ALLOW_UNAUTHENTICATED=true"
    )]
    UnauthenticatedPublicBind(IpAddr),
    /// An invalid proxy refuses to start (GOWA logs and connects directly,
    /// which would bypass the proxy the operator asked for).
    #[error("invalid WHATSAPP_PROXY: {0}")]
    InvalidProxy(String),
    #[error("send pacing needs WHATSAPP_SEND_PACING_DAILY_LIMITS or --send-pacing-daily-limits")]
    MissingSendPacingLimits,
    #[error("{env} or --{flag}: entry {entry} ({value:?}) must be a whole number of at least 1")]
    InvalidSendPacingLimit {
        env: &'static str,
        flag: &'static str,
        entry: usize,
        value: String,
    },
    #[error("invalid APP_TRUSTED_PROXIES entry {0:?}: expected an IP or CIDR")]
    InvalidTrustedProxy(String),
}

impl Config {
    pub fn credentials(&self) -> Result<Vec<Credential>, ConfigError> {
        self.basic_auth
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| match s.split_once(':') {
                Some((u, p)) if !u.is_empty() => Ok(Credential {
                    user: u.to_owned(),
                    pass: p.to_owned(),
                }),
                _ => Err(ConfigError::InvalidBasicAuth(s.to_owned())),
            })
            .collect()
    }

    /// `WHATSAPP_PROXY`, parsed; `None` = direct connection.
    pub fn proxy(&self) -> Result<Option<crate::wa::proxy::ProxyUrl>, ConfigError> {
        let raw = self.whatsapp_proxy.0.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        crate::wa::proxy::ProxyUrl::parse(raw)
            .map(Some)
            .map_err(ConfigError::InvalidProxy)
    }

    /// `APP_TRUSTED_PROXIES`: bare IPs become host routes (`/32`, `/128`).
    /// Unlike Fiber, a malformed entry refuses to start instead of being
    /// dropped silently.
    pub fn trusted_proxies(&self) -> Result<Vec<ipnet::IpNet>, ConfigError> {
        self.trusted_proxies
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<ipnet::IpNet>()
                    .or_else(|_| s.parse::<IpAddr>().map(ipnet::IpNet::from))
                    .map_err(|_| ConfigError::InvalidTrustedProxy(s.to_owned()))
            })
            .collect()
    }

    /// GOWA refuses to start unauthenticated on a public bind.
    pub fn validate(&self) -> Result<Vec<Credential>, ConfigError> {
        self.proxy()?;
        self.trusted_proxies()?;
        self.send_pacing()?;
        let creds = self.credentials()?;
        if creds.is_empty() && !self.host.is_loopback() && !self.allow_unauthenticated {
            return Err(ConfigError::UnauthenticatedPublicBind(self.host));
        }
        Ok(creds)
    }

    /// `WHATSAPP_SEND_PACING_*`; `None` when disabled. A malformed list is an
    /// error even then, so a typo never runs without the intended limits.
    pub fn send_pacing(&self) -> Result<Option<crate::device::pacing::Limits>, ConfigError> {
        let daily = pacing_limits(
            &self.send_pacing_daily_limits,
            "WHATSAPP_SEND_PACING_DAILY_LIMITS",
            "send-pacing-daily-limits",
        )?;
        let new_chats = match self.send_pacing_new_chat_limits.trim() {
            "0" => Vec::new(),
            raw => pacing_limits(
                raw,
                "WHATSAPP_SEND_PACING_NEW_CHAT_LIMITS",
                "send-pacing-new-chat-limits",
            )?,
        };
        if !self.send_pacing_enabled {
            return Ok(None);
        }
        if daily.is_empty() {
            return Err(ConfigError::MissingSendPacingLimits);
        }
        Ok(Some(crate::device::pacing::Limits {
            daily,
            new_chats,
            per_minute: self.send_pacing_per_minute,
        }))
    }

    /// `WHATSAPP_FULL_HISTORY_*` as device options (`None` when disabled).
    pub fn full_history(&self) -> Option<crate::device::FullHistory> {
        self.full_history_sync
            .then_some(crate::device::FullHistory {
                days: self.full_history_days,
                size_mb: self.full_history_size_mb,
            })
    }

    /// Base path normalised to `""` or `"/segment"` (no trailing slash).
    pub fn normalized_base_path(&self) -> String {
        let trimmed = self.base_path.trim().trim_matches('/');
        if trimmed.is_empty() {
            String::new()
        } else {
            format!("/{trimmed}")
        }
    }
}

/// GOWA `ParseSendPacingLimits`; blank means no list.
fn pacing_limits(
    raw: &str,
    env: &'static str,
    flag: &'static str,
) -> Result<Vec<usize>, ConfigError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',')
        .enumerate()
        .map(|(i, part)| {
            part.trim().parse().ok().filter(|n| *n >= 1).ok_or_else(|| {
                ConfigError::InvalidSendPacingLimit {
                    env,
                    flag,
                    entry: i + 1,
                    value: part.to_owned(),
                }
            })
        })
        .collect()
}

/// Raw `WHATSAPP_PROXY`. Kept as text so clap never echoes it (with its
/// credentials) in a parse error; [`Config::proxy`] validates it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProxySetting(String);

impl std::fmt::Debug for ProxySetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match crate::wa::proxy::ProxyUrl::parse(&self.0) {
            _ if self.0.trim().is_empty() => f.write_str("\"\""),
            Ok(url) => write!(f, "{url:?}"),
            Err(_) => f.write_str("<invalid proxy URL>"),
        }
    }
}

fn parse_proxy(raw: &str) -> Result<ProxySetting, String> {
    Ok(ProxySetting(raw.to_owned()))
}

/// `APP_TIMEZONE`: an IANA name. Empty means the default (UTC), like an
/// unset GOWA env; `Local` is rejected (GOWA pins it to UTC).
pub fn parse_timezone(raw: &str) -> Result<chrono_tz::Tz, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Ok(chrono_tz::UTC);
    }
    match name.parse::<chrono_tz::Tz>() {
        Ok(tz) if name != "Local" => Ok(tz),
        _ => Err(format!(
            "invalid timezone {raw:?} (APP_TIMEZONE or --timezone): use an IANA name such as Europe/Paris"
        )),
    }
}

/// `APP_UI_ASSET_SHA256`: empty (no pin) or 64 hex digits, optionally prefixed
/// `sha256:`; returned lowercase.
pub fn parse_sha256_pin(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    let value = value.strip_prefix("sha256:").unwrap_or(value);
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(value.to_ascii_lowercase());
    }
    Err(format!(
        "invalid SHA-256 pin {raw:?}: expected 64 hex digits"
    ))
}

/// Go `time.ParseDuration` subset: a sequence of `<number><unit>` with units
/// `h`, `m`, `s`, `ms`. Zero or negative is rejected (GOWA ignores it and
/// keeps its default; refusing it is clearer).
pub fn parse_go_duration(raw: &str) -> Result<std::time::Duration, String> {
    let bad = || format!("invalid duration {raw:?} (examples: 30s, 5m, 24h, 1h30m)");
    let mut rest = raw.trim();
    if rest.is_empty() {
        return Err(bad());
    }
    let mut total = 0f64;
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .ok_or_else(bad)?;
        let value: f64 = rest[..end].parse().map_err(|_| bad())?;
        rest = &rest[end..];
        let (unit, len) = if rest.starts_with("ms") {
            (0.001, 2)
        } else if rest.starts_with('h') {
            (3600.0, 1)
        } else if rest.starts_with('m') {
            (60.0, 1)
        } else if rest.starts_with('s') {
            (1.0, 1)
        } else {
            return Err(bad());
        };
        total += value * unit;
        rest = &rest[len..];
    }
    if total <= 0.0 {
        return Err(bad());
    }
    Ok(std::time::Duration::from_secs_f64(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_pin_is_empty_or_64_hex() {
        let hex = "AB".repeat(32);
        assert_eq!(parse_sha256_pin(""), Ok(String::new()));
        assert_eq!(parse_sha256_pin("  "), Ok(String::new()));
        assert_eq!(parse_sha256_pin(&hex), Ok(hex.to_lowercase()));
        assert_eq!(
            parse_sha256_pin(&format!("sha256:{hex}")),
            Ok(hex.to_lowercase())
        );
        assert!(parse_sha256_pin("abc").is_err());
        assert!(parse_sha256_pin(&"g".repeat(64)).is_err());
    }

    fn cfg(args: &[&str]) -> Config {
        let mut full = vec!["ruwa-gateway", "gowa"];
        full.extend_from_slice(args);
        match Cli::try_parse_from(full).unwrap().command {
            Command::Gowa(c) => *c,
            Command::Waha(_) | Command::Version => unreachable!(),
        }
    }

    #[test]
    fn refuses_public_bind_without_auth() {
        let c = cfg(&["--host", "0.0.0.0"]);
        assert!(matches!(
            c.validate(),
            Err(ConfigError::UnauthenticatedPublicBind(_))
        ));
    }

    #[test]
    fn allows_loopback_without_auth() {
        assert!(cfg(&["--host", "127.0.0.1"]).validate().unwrap().is_empty());
    }

    #[test]
    fn parses_multiple_credentials() {
        let c = cfg(&["--basic-auth", "a:1,b:2"]);
        assert_eq!(c.validate().unwrap().len(), 2);
    }

    #[test]
    fn rejects_malformed_credential() {
        assert!(cfg(&["--basic-auth", "nocolon"]).validate().is_err());
    }

    #[test]
    fn gowa_subcommand_keeps_rest_as_an_alias() {
        for name in ["gowa", "rest"] {
            let cli = Cli::try_parse_from(["ruwa-gateway", name, "--port", "3001"]).unwrap();
            match cli.command {
                Command::Gowa(c) => assert_eq!(c.port, 3001, "{name}"),
                _ => panic!("{name} is not the GOWA mode"),
            }
        }
        assert!(Cli::try_parse_from(["ruwa-gateway", "waha"]).is_ok());
    }

    #[test]
    fn full_history_is_off_by_default_and_validated() {
        let c = cfg(&[]);
        assert_eq!(c.full_history(), None);
        assert_eq!((c.full_history_days, c.full_history_size_mb), (3650, 10240));

        let c = cfg(&[
            "--full-history-sync",
            "true",
            "--full-history-days",
            "30",
            "--full-history-size-mb",
            "512",
        ]);
        assert_eq!(
            c.full_history(),
            Some(crate::device::FullHistory {
                days: 30,
                size_mb: 512
            })
        );

        for bad in [
            ["--full-history-days", "0"],
            ["--full-history-days", "30d"],
            ["--full-history-size-mb", "0"],
        ] {
            let full = ["ruwa-gateway", "gowa", bad[0], bad[1]];
            assert!(Cli::try_parse_from(full).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn autoreply_matches_gowa_and_keeps_the_old_spelling() {
        assert_eq!(cfg(&["--autoreply", "sibuk"]).auto_reply, "sibuk");
        assert_eq!(cfg(&["--autoreply=sibuk"]).auto_reply, "sibuk");
        assert_eq!(cfg(&["--auto-reply", "sibuk"]).auto_reply, "sibuk");
        assert_eq!(cfg(&[]).auto_reply, "");
    }

    #[test]
    fn short_flags_match_gowa() {
        let c = cfg(&[
            "-p",
            "3100",
            "-H",
            "127.0.0.1",
            "-d",
            "-b",
            "a:1,b:2",
            "-w",
            "http://x/a,http://x/b",
        ]);
        assert_eq!(c.port, 3100);
        assert_eq!(c.host.to_string(), "127.0.0.1");
        assert!(c.debug);
        assert_eq!(c.basic_auth, ["a:1", "b:2"]);
        assert_eq!(c.webhook, ["http://x/a", "http://x/b"]);
    }

    #[test]
    fn booleans_take_no_value_equals_or_a_separate_value() {
        // Bare flag = true (cobra `NoOptDefVal`), also before another flag.
        let c = cfg(&["--auto-mark-read", "--debug", "--ui-enabled"]);
        assert!(c.auto_mark_read && c.debug && c.ui_enabled);
        // `--flag=value`, for flags that default to true and to false.
        let c = cfg(&["--auto-mark-read=true", "--auto-download-media=false"]);
        assert!(c.auto_mark_read && !c.auto_download_media);
        let c = cfg(&["--debug=false", "--ui-auto-update=false"]);
        assert!(!c.debug && !c.ui_auto_update);
        // The pre-0.2.1 `--flag value` form keeps working.
        let c = cfg(&[
            "--full-history-sync",
            "true",
            "--auto-download-media",
            "false",
        ]);
        assert!(c.full_history_sync && !c.auto_download_media);
        // A bare flag followed by an option does not swallow it.
        let c = cfg(&["--webhook-insecure-skip-verify", "--port", "3200"]);
        assert!(c.webhook_insecure_skip_verify);
        assert_eq!(c.port, 3200);
        // Defaults are untouched.
        let c = cfg(&[]);
        assert!(!c.auto_mark_read && !c.debug && c.auto_download_media && c.ui_enabled);
        assert!(Cli::try_parse_from(["ruwa-gateway", "gowa", "--debug=maybe"]).is_err());
    }

    #[test]
    fn removed_gowa_flags_refuse_to_start() {
        // GOWA v10.4.0 / v10.6.0 refuse these flags; their env vars are ignored.
        for flag in ["--webhook-retry-delay=1s", "--account-validation=false"] {
            assert!(Cli::try_parse_from(["ruwa-gateway", "gowa", flag]).is_err());
        }
    }

    #[test]
    fn normalizes_base_path() {
        assert_eq!(
            cfg(&["--base-path", "/gowa/"]).normalized_base_path(),
            "/gowa"
        );
        assert_eq!(cfg(&[]).normalized_base_path(), "");
    }

    #[test]
    fn send_pacing_matches_gowa() {
        // GOWA `TestLoadSendPacingConfig`.
        let pacing = |enabled: &str, daily: &str, new: &str| {
            cfg(&[
                &format!("--send-pacing-enabled={enabled}"),
                &format!("--send-pacing-daily-limits={daily}"),
                &format!("--send-pacing-new-chat-limits={new}"),
            ])
            .send_pacing()
            .map(|limits| limits.map(|l| (l.daily, l.new_chats)))
            .map_err(|e| e.to_string())
        };
        assert_eq!(cfg(&[]).send_pacing(), Ok(None));
        let with_min = cfg(&[
            "--send-pacing-enabled=true",
            "--send-pacing-daily-limits=300",
            "--send-pacing-per-minute=15",
            "--send-exact-number=true",
        ]);
        assert!(with_min.send_exact_number);
        assert_eq!(with_min.send_pacing().unwrap().unwrap().per_minute, 15);
        assert_eq!(
            pacing("true", "20, 40,80", "5,10"),
            Ok(Some((vec![20, 40, 80], vec![5, 10])))
        );
        assert_eq!(pacing("true", "20", "0"), Ok(Some((vec![20], vec![]))));
        let daily = "WHATSAPP_SEND_PACING_DAILY_LIMITS or --send-pacing-daily-limits";
        for (enabled, limits, new, error) in [
            ("true", "", "5", format!("send pacing needs {daily}")),
            (
                "true",
                "20,,40",
                "",
                format!("{daily}: entry 2 (\"\") must be a whole number of at least 1"),
            ),
            (
                "false",
                "20;40",
                "",
                format!("{daily}: entry 1 (\"20;40\") must be a whole number of at least 1"),
            ),
            (
                "true",
                "0",
                "",
                format!("{daily}: entry 1 (\"0\") must be a whole number of at least 1"),
            ),
            (
                "false",
                "",
                "5,-1",
                "WHATSAPP_SEND_PACING_NEW_CHAT_LIMITS or --send-pacing-new-chat-limits: entry 2 (\"-1\") must be a whole number of at least 1".into(),
            ),
        ] {
            assert_eq!(pacing(enabled, limits, new), Err(error));
        }
    }

    #[test]
    fn proxy_timezone_and_outgoing() {
        let c = cfg(&[]);
        assert_eq!(c.proxy(), Ok(None));
        assert_eq!(c.timezone, chrono_tz::UTC);
        assert!(!c.webhook_include_outgoing);
        assert!(!c.webhook_include_raw);
        assert!(cfg(&["--webhook-include-raw"]).webhook_include_raw);

        let c = cfg(&[
            "--whatsapp-proxy",
            "socks5://u:p@h:1080",
            "--timezone",
            "Asia/Jakarta",
            "--webhook-include-outgoing",
            "true",
        ]);
        assert!(c.proxy().unwrap().is_some());
        assert_eq!(c.timezone, chrono_tz::Asia::Jakarta);
        assert!(c.webhook_include_outgoing);
        // Credentials never reach Debug output (startup logs, panics).
        assert!(!format!("{c:?}").contains("u:p"));

        assert_eq!(parse_timezone(""), Ok(chrono_tz::UTC));
        for bad in ["Local", "Mars/Olympus", "+07:00"] {
            assert!(parse_timezone(bad).is_err(), "{bad}");
        }
        assert_eq!(cfg(&["--whatsapp-proxy", "  "]).proxy(), Ok(None));
        let bad = cfg(&[
            "--host",
            "127.0.0.1",
            "--whatsapp-proxy",
            "ftp://u:pw-x9q@h",
        ]);
        assert!(!format!("{bad:?}").contains("pw-x9q"));
        let err = bad.validate().unwrap_err().to_string();
        assert!(err.starts_with("invalid WHATSAPP_PROXY"), "{err}");
        assert!(!err.contains("pw-x9q"), "{err}");
    }

    #[test]
    fn trusted_proxies_merge_global_and_status_media() {
        let c = cfg(&[]);
        assert_eq!(c.trusted_proxies(), Ok(vec![]));
        assert!(!c.webhook_device_merge_global);
        assert!(!c.ignore_status_media);
        assert!(!c.webhook_all_device_receipts);

        let c = cfg(&[
            "--webhook-all-device-receipts",
            "true",
            "--trusted-proxies",
            "0.0.0.0/0, 10.1.2.3,,::1",
            "--webhook-device-merge-global",
            "true",
            "--ignore-status-media",
            "true",
        ]);
        let nets: Vec<String> = c
            .trusted_proxies()
            .unwrap()
            .iter()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(nets, ["0.0.0.0/0", "10.1.2.3/32", "::1/128"]);
        assert!(c.webhook_device_merge_global);
        assert!(c.ignore_status_media);
        assert!(c.webhook_all_device_receipts);

        let bad = cfg(&["--host", "127.0.0.1", "--trusted-proxies", "10.0.0.0/33"]);
        assert_eq!(
            bad.validate(),
            Err(ConfigError::InvalidTrustedProxy("10.0.0.0/33".into()))
        );
    }

    #[test]
    fn go_durations() {
        use std::time::Duration;
        assert_eq!(
            parse_go_duration("24h").unwrap(),
            Duration::from_secs(86_400)
        );
        assert_eq!(parse_go_duration("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(
            parse_go_duration("1h30m").unwrap(),
            Duration::from_secs(5_400)
        );
        assert_eq!(
            parse_go_duration("1.5s").unwrap(),
            Duration::from_millis(1_500)
        );
        assert_eq!(
            parse_go_duration("250ms").unwrap(),
            Duration::from_millis(250)
        );
        for bad in ["", "5", "m", "0s", "5x", "-1m"] {
            assert!(parse_go_duration(bad).is_err(), "{bad}");
        }
    }
}
