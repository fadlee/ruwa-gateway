//! WAHA webhook delivery (`modules/waha-webhook`): one POST per configured
//! webhook (global from `WHATSAPP_HOOK_*` plus the session's
//! `config.webhooks`) for each event it subscribes to.
//! - headers: `X-Webhook-Request-Id`, `X-Webhook-Timestamp` (event ms),
//!   `X-Webhook-Hmac` + `X-Webhook-Hmac-Algorithm: sha512` with an HMAC key,
//!   `User-Agent: WAHA/<version>`, custom headers;
//! - retries: `attempts` (default 15) after the first try, `delaySeconds`
//!   (default 2) with policy `linear` / `exponential` / `constant` (default);
//! - TLS certificates are not verified (WAHA's `rejectUnauthorized: false`).

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha512;

use super::config::RetryPolicy;

const DEFAULT_ATTEMPTS: u32 = 15;
const DEFAULT_DELAY_SECONDS: f64 = 2.0;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Every WAHA event name (`WAHAEvents`).
pub const ALL_EVENTS: &[&str] = &[
    "session.status",
    "message",
    "message.reaction",
    "message.any",
    "message.ack",
    "message.ack.group",
    "message.waiting",
    "message.revoked",
    "message.edited",
    "state.change",
    "group.join",
    "group.leave",
    "group.v2.join",
    "group.v2.leave",
    "group.v2.update",
    "group.v2.participants",
    "group.v2.participants.join-request",
    "group.v2.participants.tag",
    "presence.update",
    "poll.vote",
    "poll.vote.failed",
    "chat.archive",
    "call.received",
    "call.accepted",
    "call.rejected",
    "label.upsert",
    "label.deleted",
    "label.chat.added",
    "label.chat.deleted",
    "event.response",
    "event.response.failed",
    "engine.event",
];

/// `*` covers all but the internal `state.change` and `engine.event`
/// (`WAHAEventsWild`).
fn wild() -> impl Iterator<Item = &'static str> {
    ALL_EVENTS
        .iter()
        .copied()
        .filter(|e| *e != "state.change" && *e != "engine.event")
}

/// WAHA `EventWildUnmask`: `*`, `prefix.*`, exact names; unknown names are
/// dropped with a warning.
pub fn unmask(events: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |e: &str| {
        if !out.iter().any(|o| o == e) {
            out.push(e.to_owned());
        }
    };
    for event in events.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        if event == "*" {
            wild().for_each(&mut push);
        } else if let Some((prefix, _)) = event.split_once('*') {
            let matched: Vec<&str> = wild().filter(|k| k.starts_with(prefix)).collect();
            if matched.is_empty() {
                tracing::warn!(event, "ignoring unknown webhook event");
            }
            matched.into_iter().for_each(&mut push);
        } else if ALL_EVENTS.contains(&event) {
            push(event);
        } else {
            tracing::warn!(event, "ignoring unknown webhook event");
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, serde::Serialize)]
pub struct HmacConfig {
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetriesConfig {
    #[serde(default)]
    pub delay_seconds: Option<f64>,
    #[serde(default)]
    pub attempts: Option<u32>,
    #[serde(default)]
    pub policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
pub struct CustomHeader {
    pub name: String,
    pub value: String,
}

/// WAHA `WebhookConfig`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookConfig {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub hmac: Option<HmacConfig>,
    #[serde(default)]
    pub retries: Option<RetriesConfig>,
    #[serde(default)]
    pub custom_headers: Option<Vec<CustomHeader>>,
}

/// A webhook ready to deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub url: String,
    pub events: Vec<String>,
    pub hmac_key: Option<String>,
    pub attempts: u32,
    pub delay: Duration,
    pub policy: Option<RetryPolicy>,
    pub headers: Vec<(String, String)>,
}

impl Target {
    /// `None` without a URL or events (WAHA skips such webhooks).
    pub fn from_config(config: &WebhookConfig) -> Option<Self> {
        let events = unmask(&config.events);
        if config.url.trim().is_empty() || events.is_empty() {
            return None;
        }
        let retries = config.retries.clone().unwrap_or_default();
        Some(Self {
            url: config.url.trim().to_owned(),
            events,
            hmac_key: config
                .hmac
                .as_ref()
                .and_then(|h| h.key.clone())
                .filter(|k| !k.is_empty()),
            attempts: retries.attempts.unwrap_or(DEFAULT_ATTEMPTS),
            delay: Duration::from_secs_f64(
                retries
                    .delay_seconds
                    .unwrap_or(DEFAULT_DELAY_SECONDS)
                    .max(0.0),
            ),
            policy: retries.policy.as_deref().and_then(RetryPolicy::parse),
            headers: config
                .custom_headers
                .iter()
                .flatten()
                .map(|h| (h.name.clone(), h.value.clone()))
                .collect(),
        })
    }

    pub fn wants(&self, event: &str) -> bool {
        self.events.iter().any(|e| e == event)
    }

    /// Delay before retry `n` (1-based), WAHA `buildRetryDelay`.
    pub fn retry_delay(&self, n: u32) -> Duration {
        if self.delay.is_zero() {
            return Duration::ZERO;
        }
        match self.policy {
            Some(RetryPolicy::Linear) => self.delay * n,
            Some(RetryPolicy::Exponential) => {
                let base = self.delay * 2u32.saturating_pow(n.min(16));
                // 0-20% jitter, like WAHA's `exponentialDelay`.
                let jitter = (uuid::Uuid::new_v4().as_u128() % 1000) as f64 / 1000.0 * 0.2;
                base + base.mul_f64(jitter)
            }
            Some(RetryPolicy::Constant) | None => self.delay,
        }
    }
}

/// `WHATSAPP_HOOK_CUSTOM_HEADERS`: `Name:Value;Name2:Value2`.
pub fn parse_custom_headers(raw: &str) -> Result<Vec<CustomHeader>, String> {
    raw.split(';')
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| match h.split_once(':') {
            Some((name, value)) => Ok(CustomHeader {
                name: name.to_owned(),
                value: value.to_owned(),
            }),
            None => Err(format!(
                "WHATSAPP_HOOK_CUSTOM_HEADERS - Invalid custom header, no ':' found in '{h}'"
            )),
        })
        .collect()
}

/// Hex HMAC-SHA512 of the body.
pub fn hmac_sha512(body: &[u8], key: &str) -> String {
    let mut mac =
        Hmac::<Sha512>::new_from_slice(key.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[derive(Clone)]
pub struct Sender {
    http: reqwest::Client,
}

impl Sender {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .danger_accept_invalid_certs(true)
                .build()?,
        })
    }

    /// Deliver `envelope` to `target` in the background.
    pub fn send(&self, target: &Target, envelope: &Value) {
        let body = match serde_json::to_vec(envelope) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(%error, "webhook marshal failed");
                return;
            }
        };
        let timestamp = envelope
            .get("timestamp")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        let event = envelope
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let http = self.http.clone();
        let target = target.clone();
        tokio::spawn(async move {
            if let Err(error) = deliver(&http, &target, body, timestamp).await {
                tracing::warn!(url = %target.url, event, %error, "webhook delivery failed");
            }
        });
    }
}

async fn deliver(
    http: &reqwest::Client,
    target: &Target,
    body: Vec<u8>,
    timestamp: i64,
) -> anyhow::Result<()> {
    let request_id = uuid::Uuid::new_v4().simple().to_string();
    let hmac = target.hmac_key.as_deref().map(|k| hmac_sha512(&body, k));
    let mut last_error = None;
    for attempt in 0..=target.attempts {
        if attempt > 0 {
            tokio::time::sleep(target.retry_delay(attempt)).await;
        }
        let mut req = http
            .post(&target.url)
            .header("content-type", "application/json")
            .header("User-Agent", format!("WAHA/{}", super::WAHA_VERSION))
            .header("X-Webhook-Request-Id", &request_id)
            .header("X-Webhook-Timestamp", timestamp.to_string());
        if let Some(hmac) = &hmac {
            req = req
                .header("X-Webhook-Hmac", hmac)
                .header("X-Webhook-Hmac-Algorithm", "sha512");
        }
        for (name, value) in &target.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        crate::sysmetrics::inc_webhook_attempt();
        match req.body(body.clone()).send().await {
            Ok(res) if res.status().is_success() => {
                crate::sysmetrics::inc_webhook_delivery(true);
                tracing::info!(url = %target.url, attempt, "webhook delivered");
                return Ok(());
            }
            Ok(res) => {
                last_error = Some(anyhow::anyhow!(
                    "webhook returned status {}",
                    res.status().as_u16()
                ))
            }
            Err(error) => last_error = Some(error.into()),
        }
    }
    crate::sysmetrics::inc_webhook_delivery(false);
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("webhook failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmasks_like_waha() {
        let all = unmask(&["*".into()]);
        assert!(all.contains(&"message".to_owned()));
        assert!(!all.contains(&"state.change".to_owned()));
        assert!(!all.contains(&"engine.event".to_owned()));

        let msgs = unmask(&["message.*".into()]);
        assert!(msgs.contains(&"message.ack".to_owned()));
        assert!(!msgs.contains(&"message".to_owned()));

        assert_eq!(
            unmask(&["message".into(), "nope".into(), "message".into()]),
            vec!["message".to_owned()]
        );
    }

    #[test]
    fn target_needs_url_and_events() {
        let mut c = WebhookConfig {
            url: "http://x".into(),
            events: vec![],
            ..Default::default()
        };
        assert!(Target::from_config(&c).is_none());
        c.events = vec!["message".into()];
        let t = Target::from_config(&c).unwrap();
        assert_eq!(t.attempts, 15);
        assert_eq!(t.delay, Duration::from_secs(2));
        assert_eq!(t.retry_delay(3), Duration::from_secs(2));
    }

    #[test]
    fn retry_delays() {
        let mut t = Target::from_config(&WebhookConfig {
            url: "http://x".into(),
            events: vec!["message".into()],
            retries: Some(RetriesConfig {
                delay_seconds: Some(1.0),
                attempts: Some(3),
                policy: Some("linear".into()),
            }),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(t.retry_delay(3), Duration::from_secs(3));
        t.policy = Some(RetryPolicy::Exponential);
        let d = t.retry_delay(2);
        assert!(d >= Duration::from_secs(4) && d <= Duration::from_millis(4800));
    }

    #[test]
    fn custom_headers() {
        let h = parse_custom_headers("A:1; B:two").unwrap();
        assert_eq!(h[1].name, "B");
        assert_eq!(h[1].value, "two");
        assert!(parse_custom_headers("broken").is_err());
    }

    #[test]
    fn hmac_is_sha512_hex() {
        // HMAC-SHA512("key", "The quick brown fox jumps over the lazy dog")
        assert_eq!(
            hmac_sha512(b"The quick brown fox jumps over the lazy dog", "key"),
            "b42af09057bac1e2d41708e48a902e09b5ff7f12ab428a4fe86653c73dd248fb82f948a549f7b791a5b41915ee4d1ec3935357e4e2317250d0372afa2ebeeb3a"
        );
    }
}
