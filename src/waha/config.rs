//! `ruwa waha` flags and env vars. Names mirror WAHA (`.env.example`,
//! `config.service.ts`) so a WAHA `.env` works as is; options WAHA does not
//! have keep their `ruwa gowa` names (`APP_HOST`, `DB_URI`).

use std::{net::IpAddr, time::Duration};

use clap::Args;

#[derive(Debug, Clone, Args)]
pub struct WahaConfig {
    /// Listen port (`PORT` wins when set, like WAHA).
    #[arg(long, env = "WHATSAPP_API_PORT", default_value_t = 3000)]
    pub port: u16,

    /// Bind address (not a WAHA setting; WAHA always binds every interface).
    #[arg(long, env = "APP_HOST", default_value = "0.0.0.0")]
    pub host: IpAddr,

    #[arg(long, env = "WHATSAPP_API_SCHEMA", default_value = "http")]
    pub schema: String,

    #[arg(long, env = "WHATSAPP_API_HOSTNAME", default_value = "localhost")]
    pub hostname: String,

    /// Public URL used in media links (`{base}/api/files/...`); default
    /// `{schema}://{hostname}:{port}`.
    #[arg(long = "base-url", env = "WAHA_BASE_URL", default_value = "")]
    pub base_url: String,

    /// API key (`X-Api-Key`), plain or `sha512:<hex>`.
    #[arg(
        long = "api-key",
        env = "WAHA_API_KEY",
        default_value = "",
        hide_env_values = true
    )]
    pub api_key: String,

    /// Older name of `WAHA_API_KEY`; wins when set.
    #[arg(
        long = "whatsapp-api-key",
        env = "WHATSAPP_API_KEY",
        default_value = "",
        hide_env_values = true
    )]
    pub whatsapp_api_key: String,

    /// Run without an API key (WAHA otherwise generates one).
    #[arg(
        long = "no-api-key",
        env = "WAHA_NO_API_KEY",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    pub no_api_key: bool,

    /// Paths served without the API key.
    #[arg(
        long = "api-key-exclude-path",
        env = "WHATSAPP_API_KEY_EXCLUDE_PATH",
        value_delimiter = ','
    )]
    pub api_key_exclude_path: Vec<String>,

    /// Global webhook URL.
    #[arg(long = "hook-url", env = "WHATSAPP_HOOK_URL", default_value = "")]
    pub hook_url: String,

    #[arg(
        long = "hook-events",
        env = "WHATSAPP_HOOK_EVENTS",
        value_delimiter = ','
    )]
    pub hook_events: Vec<String>,

    #[arg(
        long = "hook-hmac-key",
        env = "WHATSAPP_HOOK_HMAC_KEY",
        default_value = "",
        hide_env_values = true
    )]
    pub hook_hmac_key: String,

    #[arg(long = "hook-retries-policy", env = "WHATSAPP_HOOK_RETRIES_POLICY")]
    pub hook_retries_policy: Option<String>,

    #[arg(
        long = "hook-retries-delay-seconds",
        env = "WHATSAPP_HOOK_RETRIES_DELAY_SECONDS"
    )]
    pub hook_retries_delay_seconds: Option<f64>,

    #[arg(long = "hook-retries-attempts", env = "WHATSAPP_HOOK_RETRIES_ATTEMPTS")]
    pub hook_retries_attempts: Option<u32>,

    /// `Name:Value` pairs separated by `;`.
    #[arg(
        long = "hook-custom-headers",
        env = "WHATSAPP_HOOK_CUSTOM_HEADERS",
        default_value = ""
    )]
    pub hook_custom_headers: String,

    /// Sessions created (if missing) and started at boot.
    #[arg(
        long = "start-session",
        env = "WHATSAPP_START_SESSION",
        value_delimiter = ','
    )]
    pub start_session: Vec<String>,

    /// Start every session at boot, not only those running at shutdown.
    #[arg(
        long = "restart-all-sessions",
        env = "WHATSAPP_RESTART_ALL_SESSIONS",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    pub restart_all_sessions: bool,

    #[arg(
        long = "proxy-server",
        env = "WHATSAPP_PROXY_SERVER",
        default_value = "",
        hide_env_values = true
    )]
    pub proxy_server: String,

    #[arg(
        long = "proxy-server-scheme",
        env = "WHATSAPP_PROXY_SERVER_SCHEME",
        default_value = ""
    )]
    pub proxy_server_scheme: String,

    #[arg(
        long = "proxy-server-username",
        env = "WHATSAPP_PROXY_SERVER_USERNAME",
        default_value = "",
        hide_env_values = true
    )]
    pub proxy_server_username: String,

    #[arg(
        long = "proxy-server-password",
        env = "WHATSAPP_PROXY_SERVER_PASSWORD",
        default_value = "",
        hide_env_values = true
    )]
    pub proxy_server_password: String,

    /// Linked-device name shown on the phone.
    #[arg(
        long = "client-device-name",
        env = "WAHA_CLIENT_DEVICE_NAME",
        default_value = "Chrome"
    )]
    pub client_device_name: String,

    /// Download media of incoming messages for events.
    #[arg(
        long = "events-download-media",
        env = "WAHA_EVENTS_DOWNLOAD_MEDIA",
        action = clap::ArgAction::Set
    )]
    pub events_download_media: Option<bool>,

    /// Deprecated WAHA name of `WAHA_EVENTS_DOWNLOAD_MEDIA`.
    #[arg(
        long = "download-media",
        env = "WHATSAPP_DOWNLOAD_MEDIA",
        action = clap::ArgAction::Set
    )]
    pub download_media: Option<bool>,

    /// Where downloaded media is kept, served under `/api/files`.
    #[arg(
        long = "files-folder",
        env = "WHATSAPP_FILES_FOLDER",
        default_value = "storages/files"
    )]
    pub files_folder: String,

    /// Seconds a downloaded file is kept; 0 keeps it.
    #[arg(
        long = "files-lifetime",
        env = "WHATSAPP_FILES_LIFETIME",
        default_value_t = 180
    )]
    pub files_lifetime: u64,

    /// `debug` turns on debug logging.
    #[arg(long = "log-level", env = "WAHA_LOG_LEVEL", default_value = "info")]
    pub log_level: String,

    #[arg(long = "worker-id", env = "WAHA_WORKER_ID")]
    pub worker_id: Option<String>,

    #[arg(
        long = "session-config-ignore-status",
        env = "WAHA_SESSION_CONFIG_IGNORE_STATUS",
        action = clap::ArgAction::Set
    )]
    pub ignore_status: Option<bool>,

    #[arg(
        long = "session-config-ignore-groups",
        env = "WAHA_SESSION_CONFIG_IGNORE_GROUPS",
        action = clap::ArgAction::Set
    )]
    pub ignore_groups: Option<bool>,

    #[arg(
        long = "session-config-ignore-channels",
        env = "WAHA_SESSION_CONFIG_IGNORE_CHANNELS",
        action = clap::ArgAction::Set
    )]
    pub ignore_channels: Option<bool>,

    #[arg(
        long = "session-config-ignore-broadcast",
        env = "WAHA_SESSION_CONFIG_IGNORE_BROADCAST",
        action = clap::ArgAction::Set
    )]
    pub ignore_broadcast: Option<bool>,

    #[arg(long, env = "DB_URI", default_value = "file:storages/ruwa.db")]
    pub db_uri: String,
}

/// WAHA retry policy for webhook deliveries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RetryPolicy {
    #[default]
    Linear,
    Exponential,
    Constant,
}

impl RetryPolicy {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linear" => Some(Self::Linear),
            "exponential" => Some(Self::Exponential),
            "constant" => Some(Self::Constant),
            _ => None,
        }
    }
}

/// Keys WAHA treats as unset (`core/auth/config.ts`): it generates a random
/// key instead of trusting these.
const WEAK_KEYS: &[&str] = &[
    "",
    "123",
    "321",
    "waha",
    "admin",
    "00000000000000000000000000000000",
    "11111111111111111111111111111111",
    "sha512:98b6d128682e280b74b324ca82a6bae6e8a3f7174e0605bfd52eb9948fad8984854ec08f7652f32055c4a9f12b69add4850481d9503a7f2225501671d6124648",
];

/// How requests are authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiKey {
    None,
    Plain(String),
    /// Lowercase hex SHA-512 of the key.
    Sha512(String),
}

impl WahaConfig {
    /// Effective port: `PORT` wins over `WHATSAPP_API_PORT` (WAHA).
    pub fn effective_port(&self) -> u16 {
        std::env::var("PORT")
            .ok()
            .and_then(|p| p.trim().parse().ok())
            .unwrap_or(self.port)
    }

    pub fn base_url(&self) -> String {
        let base = if self.base_url.trim().is_empty() {
            format!(
                "{}://{}:{}",
                self.schema,
                self.hostname,
                self.effective_port()
            )
        } else {
            self.base_url.trim().to_owned()
        };
        base.trim_end_matches('/').to_owned()
    }

    /// WAHA `AuthConfig`: `WHATSAPP_API_KEY` wins over `WAHA_API_KEY`; a
    /// missing or well-known key is replaced by a random one (`generated`
    /// is then true) unless `WAHA_NO_API_KEY` is set.
    pub fn api_key(&self) -> (ApiKey, bool) {
        let raw = if self.whatsapp_api_key.is_empty() {
            self.api_key.trim()
        } else {
            self.whatsapp_api_key.trim()
        };
        if WEAK_KEYS.contains(&raw) {
            if self.no_api_key {
                return (ApiKey::None, false);
            }
            return (
                ApiKey::Plain(uuid::Uuid::new_v4().simple().to_string()),
                true,
            );
        }
        match raw.strip_prefix("sha512:") {
            Some(hash) => (ApiKey::Sha512(hash.to_ascii_lowercase()), false),
            None => (ApiKey::Plain(raw.to_owned()), false),
        }
    }

    pub fn excluded_paths(&self) -> Vec<String> {
        self.api_key_exclude_path
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .map(|p| {
                if p.starts_with('/') {
                    p.to_owned()
                } else {
                    format!("/{p}")
                }
            })
            .collect()
    }

    pub fn download_media(&self) -> bool {
        self.events_download_media
            .or(self.download_media)
            .unwrap_or(true)
    }

    pub fn debug(&self) -> bool {
        self.log_level.eq_ignore_ascii_case("debug") || self.log_level.eq_ignore_ascii_case("trace")
    }

    /// `WHATSAPP_PROXY_SERVER` (+ scheme, credentials) as a proxy URL
    /// (WAHA `getProxyUrl`); `None` without a server.
    pub fn proxy(&self) -> Result<Option<crate::wa::proxy::ProxyUrl>, String> {
        let server = self.proxy_server.trim();
        if server.is_empty() {
            return Ok(None);
        }
        let scheme = if self.proxy_server_scheme.is_empty() {
            "http"
        } else {
            self.proxy_server_scheme.as_str()
        };
        let url = proxy_url(
            server,
            scheme,
            &self.proxy_server_username,
            &self.proxy_server_password,
        );
        crate::wa::proxy::ProxyUrl::parse(&url)
            .map(Some)
            .map_err(|e| format!("invalid WHATSAPP_PROXY_SERVER: {e}"))
    }

    /// `WHATSAPP_PROXY_SERVER` as WAHA's `ProxyConfig`; `None` without a server.
    pub fn env_proxy(&self) -> Option<super::proxy::ProxyConfig> {
        let server = self.proxy_server.trim();
        let opt = |v: &str| (!v.is_empty()).then(|| v.to_owned());
        (!server.is_empty()).then(|| super::proxy::ProxyConfig {
            scheme: opt(&self.proxy_server_scheme),
            server: server.to_owned(),
            username: opt(&self.proxy_server_username),
            password: opt(&self.proxy_server_password),
        })
    }

    pub fn retry_policy(&self) -> Result<Option<RetryPolicy>, String> {
        match self.hook_retries_policy.as_deref().map(str::trim) {
            None | Some("") => Ok(None),
            Some(raw) => RetryPolicy::parse(raw)
                .map(Some)
                .ok_or_else(|| format!("invalid WHATSAPP_HOOK_RETRIES_POLICY {raw:?}")),
        }
    }

    pub fn files_lifetime(&self) -> Option<Duration> {
        (self.files_lifetime > 0).then(|| Duration::from_secs(self.files_lifetime))
    }
}

/// WAHA `getProxyUrl`: add the scheme when missing, then the credentials.
pub fn proxy_url(server: &str, scheme: &str, username: &str, password: &str) -> String {
    let server = server.trim();
    let (scheme, rest) = match server.split_once("://") {
        Some((s, r)) => (s.to_owned(), r.to_owned()),
        None => (scheme.to_owned(), server.to_owned()),
    };
    let enc = |v: &str| {
        percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    let auth = match (username.is_empty(), password.is_empty()) {
        (true, _) => String::new(),
        (false, true) => format!("{}@", enc(username)),
        (false, false) => format!("{}:{}@", enc(username), enc(password)),
    };
    format!("{scheme}://{auth}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Cli, Command};
    use clap::Parser;

    fn cfg(args: &[&str]) -> WahaConfig {
        let mut full = vec!["ruwa-gateway", "waha"];
        full.extend_from_slice(args);
        match Cli::try_parse_from(full).unwrap().command {
            Command::Waha(c) => *c,
            _ => unreachable!(),
        }
    }

    #[test]
    fn api_key_rules() {
        let (key, generated) = cfg(&["--api-key", "secret-key"]).api_key();
        assert_eq!(key, ApiKey::Plain("secret-key".into()));
        assert!(!generated);

        let (key, _) = cfg(&["--api-key", "a", "--whatsapp-api-key", "b"]).api_key();
        assert_eq!(key, ApiKey::Plain("b".into()));

        let (key, _) = cfg(&["--api-key", "sha512:ABCDEF"]).api_key();
        assert_eq!(key, ApiKey::Sha512("abcdef".into()));

        let (key, generated) = cfg(&["--api-key", "admin"]).api_key();
        assert!(matches!(key, ApiKey::Plain(k) if k.len() == 32));
        assert!(generated);

        let (key, generated) = cfg(&["--no-api-key", "true"]).api_key();
        assert_eq!(key, ApiKey::None);
        assert!(!generated);
    }

    #[test]
    fn base_url_and_paths() {
        let c = cfg(&["--hostname", "example.com", "--port", "4000"]);
        if std::env::var("PORT").is_err() {
            assert_eq!(c.base_url(), "http://example.com:4000");
        }
        let c = cfg(&["--base-url", "https://wa.example.com/"]);
        assert_eq!(c.base_url(), "https://wa.example.com");
        let c = cfg(&["--api-key-exclude-path", "health,/ping"]);
        assert_eq!(c.excluded_paths(), vec!["/health", "/ping"]);
    }

    #[test]
    fn proxy_url_like_waha() {
        assert_eq!(proxy_url("host:3128", "http", "", ""), "http://host:3128");
        assert_eq!(
            proxy_url("socks5://host:1080", "http", "u", "p@ss"),
            "socks5://u:p%40ss@host:1080"
        );
    }

    #[test]
    fn media_download_default_on() {
        assert!(cfg(&[]).download_media());
        assert!(!cfg(&["--download-media", "false"]).download_media());
        assert!(
            cfg(&[
                "--download-media",
                "false",
                "--events-download-media",
                "true"
            ])
            .download_media()
        );
    }
}
