//! Webhook delivery, mirroring GOWA `infrastructure/whatsapp/webhook.go` and
//! `webhook_forward.go`:
//! - body is the JSON envelope; keys are sorted (Go marshals maps sorted, and
//!   serde_json's default `Map` is a `BTreeMap`),
//! - `X-Hub-Signature-256: sha256=<hex HMAC-SHA256(body, secret)>`,
//! - 5 attempts per URL, backoff 1s doubling, 10s request timeout,
//! - event allow-list (`WHATSAPP_WEBHOOK_EVENTS`, case-insensitive),
//! - JID ignore list (`WHATSAPP_WEBHOOK_IGNORE_JIDS`, `@suffix` wildcards),
//! - `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL`: a device webhook adds to the
//!   global URLs instead of replacing them.

use std::{collections::BTreeMap, time::Duration};

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::storage::registry::DeviceWebhook;

pub const SIGNATURE_HEADER: &str = "X-Hub-Signature-256";
pub const WEBHOOK_REQUEST_ID_HEADER: &str = "X-Webhook-Request-Id";
pub const WEBHOOK_ATTEMPT_HEADER: &str = "X-Webhook-Attempt";
pub const WEBHOOK_TIMESTAMP_HEADER: &str = "X-Webhook-Timestamp";
pub const WEBHOOK_SIGNATURE_HEADER: &str = "X-Webhook-Signature-256";
const DEFAULT_MAX_ATTEMPTS: u32 = 5;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Payload keys checked against the ignore list (GOWA `payloadIdentityKeys`).
const IDENTITY_KEYS: [&str; 6] = [
    "chat_id",
    "from",
    "chat_lid",
    "from_lid",
    "sender_alt",
    "recipient_alt",
];

#[derive(Debug, Clone)]
pub struct WebhookConfig {
    pub urls: Vec<String>,
    pub secret: String,
    pub events: Vec<String>,
    pub ignore_jids: Vec<String>,
    pub insecure_skip_verify: bool,
    /// `WHATSAPP_WEBHOOK_DEVICE_MERGE_GLOBAL`.
    pub merge_global: bool,
    /// `WHATSAPP_WEBHOOK_MAX_ATTEMPTS` (1–20, default 5).
    pub max_attempts: u32,
    /// `WHATSAPP_WEBHOOK_TIMEOUT` (default 10s).
    pub timeout: Duration,
    /// `WHATSAPP_WEBHOOK_HEADERS` (sent to global URLs only).
    pub headers: BTreeMap<String, String>,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        Self {
            urls: Vec::new(),
            secret: String::new(),
            events: Vec::new(),
            ignore_jids: Vec::new(),
            insecure_skip_verify: false,
            merge_global: false,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            timeout: DEFAULT_REQUEST_TIMEOUT,
            headers: BTreeMap::new(),
        }
    }
}

/// Parses `Name: Value` pairs from `WHATSAPP_WEBHOOK_HEADERS`.
pub fn parse_header_pairs(raw: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for item in raw {
        if let Some((k, v)) = item.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() {
                out.insert(k.to_owned(), v.to_owned());
            }
        }
    }
    out
}

/// Effective delivery target for one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub urls: Vec<String>,
    pub secret: String,
    pub events: Vec<String>,
    pub insecure_skip_verify: bool,
    pub headers: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct Dispatcher {
    config: WebhookConfig,
    http: reqwest::Client,
    http_insecure: reqwest::Client,
    /// Drops every event, device webhooks included (`ruwa waha`).
    disabled: bool,
    hub: Option<crate::device::hub::Hub>,
}

impl Dispatcher {
    pub fn with_hub(mut self, hub: crate::device::hub::Hub) -> Self {
        self.hub = Some(hub);
        self
    }

    pub fn new(mut config: WebhookConfig) -> anyhow::Result<Self> {
        config.max_attempts = config.max_attempts.clamp(1, 20);
        if config.timeout.is_zero() {
            config.timeout = DEFAULT_REQUEST_TIMEOUT;
        }
        let timeout = config.timeout;
        let build = |insecure| {
            reqwest::Client::builder()
                .timeout(timeout)
                .danger_accept_invalid_certs(insecure)
                .build()
        };
        Ok(Self {
            config,
            http: build(false)?,
            http_insecure: build(true)?,
            disabled: false,
            hub: None,
        })
    }

    /// A dispatcher that never delivers, for API modes with their own
    /// webhooks: GOWA per-device webhooks stored by `ruwa gowa` stay silent.
    pub fn disabled() -> anyhow::Result<Self> {
        Ok(Self {
            disabled: true,
            ..Self::new(WebhookConfig::default())?
        })
    }

    /// Whether events can be delivered at all; callers skip building
    /// envelopes when not.
    pub fn enabled(&self) -> bool {
        !self.disabled
    }

    /// GOWA `forwardPayloadWithWebhookConfig`: a device override applies only
    /// when it has a URL; its secret and event list fall back to the global
    /// ones when empty. Device headers apply only to device URLs.
    pub fn target(&self, device: &DeviceWebhook) -> Target {
        let device_urls: Vec<String> = device
            .webhook_url
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty())
            .collect();
        if device_urls.is_empty() {
            return Target {
                urls: self.config.urls.clone(),
                secret: self.config.secret.clone(),
                events: self.config.events.clone(),
                insecure_skip_verify: self.config.insecure_skip_verify,
                headers: self.config.headers.clone(),
            };
        }
        let secret = if device.webhook_secret.is_empty() {
            self.config.secret.clone()
        } else {
            device.webhook_secret.clone()
        };
        let events = if device.webhook_events.trim().is_empty() {
            self.config.events.clone()
        } else {
            device
                .webhook_events
                .split(',')
                .map(|e| e.trim().to_owned())
                .collect()
        };
        Target {
            urls: device_urls,
            secret,
            events,
            insecure_skip_verify: device.webhook_insecure_skip_verify,
            headers: device.webhook_headers.clone(),
        }
    }

    /// Delivery legs for one event after the event and JID filters: the
    /// device (or global) target, plus, with `merge_global` and a device
    /// URL, the global URLs under the global secret and event list. A global
    /// URL equal to a delivering device URL is not hit twice; when the device
    /// filter drops the event, that URL still gets it as a global target
    /// (GOWA `forwardPayloadWithWebhookConfig`).
    pub fn legs(
        &self,
        event: &str,
        envelope: &Map<String, Value>,
        device: &DeviceWebhook,
    ) -> Vec<Target> {
        if jid_ignored(&self.config.ignore_jids, envelope) {
            return vec![];
        }
        let primary = self.target(device);
        let device_has_url = device
            .webhook_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty());
        let primary_allowed = !primary.urls.is_empty() && event_allowed(&primary.events, event);
        let mut legs = Vec::with_capacity(2);
        if self.config.merge_global && device_has_url && event_allowed(&self.config.events, event) {
            let urls: Vec<String> = self
                .config
                .urls
                .iter()
                .filter(|u| !(primary_allowed && primary.urls.contains(u)))
                .cloned()
                .collect();
            if !urls.is_empty() {
                legs.push(Target {
                    urls,
                    secret: self.config.secret.clone(),
                    events: self.config.events.clone(),
                    insecure_skip_verify: self.config.insecure_skip_verify,
                    headers: self.config.headers.clone(),
                });
            }
        }
        if primary_allowed {
            legs.insert(0, primary);
        }
        legs
    }

    /// Filter, sign, and deliver `envelope` in the background.
    /// `envelope` must already carry `event`, `device_id`, `payload`.
    pub fn send(&self, event: &str, envelope: Map<String, Value>, device: &DeviceWebhook) {
        if self.disabled {
            return;
        }
        if let Some(hub) = &self.hub {
            let device_id = envelope
                .get("device_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            hub.publish_event(device_id, event, envelope.clone());
        }
        let legs = self.legs(event, &envelope, device);
        if legs.is_empty() {
            tracing::debug!(event, "webhook skipped by filter");
            return;
        }
        let body = match serde_json::to_vec(&envelope) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(%error, "webhook marshal failed");
                return;
            }
        };
        let max_attempts = self.config.max_attempts;
        let timeout = self.config.timeout;
        for target in legs {
            let signature = sign(&body, &target.secret);
            let http = if target.insecure_skip_verify {
                &self.http_insecure
            } else {
                &self.http
            };
            for url in target.urls {
                let http = http.clone();
                let body = body.clone();
                let signature = signature.clone();
                let secret = target.secret.clone();
                let headers = target.headers.clone();
                let event = event.to_owned();
                tokio::spawn(async move {
                    let delivery = deliver(
                        &http,
                        &url,
                        body,
                        &signature,
                        &secret,
                        &headers,
                        max_attempts,
                    );
                    let budget = delivery_budget(max_attempts, timeout);
                    let result = match tokio::time::timeout(budget, delivery).await {
                        Ok(result) => result,
                        Err(_) => {
                            crate::sysmetrics::inc_webhook_delivery(false);
                            Err(anyhow::anyhow!(
                                "webhook delivery budget of {budget:?} exceeded"
                            ))
                        }
                    };
                    if let Err(error) = result {
                        tracing::warn!(%url, event, %error, "webhook delivery failed");
                    }
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn deliver(
    http: &reqwest::Client,
    url: &str,
    body: Vec<u8>,
    signature: &str,
    secret: &str,
    headers: &BTreeMap<String, String>,
    max_attempts: u32,
) -> anyhow::Result<()> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let mut last_error = None;
    for attempt in 1..=max_attempts {
        let ts = chrono::Utc::now().timestamp();
        let ts_sig = sign_timestamped(ts, &body, secret);
        let mut req = http
            .post(url)
            .header("Content-Type", "application/json")
            .header(SIGNATURE_HEADER, format!("sha256={signature}"))
            .header(WEBHOOK_REQUEST_ID_HEADER, &request_id)
            .header(WEBHOOK_ATTEMPT_HEADER, attempt.to_string())
            .header(WEBHOOK_TIMESTAMP_HEADER, ts.to_string())
            .header(WEBHOOK_SIGNATURE_HEADER, format!("sha256={ts_sig}"));
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        crate::sysmetrics::inc_webhook_attempt();
        let result = req.body(body.clone()).send().await;
        match result {
            Ok(res) if res.status().is_success() => {
                crate::sysmetrics::inc_webhook_delivery(true);
                tracing::info!(url, attempt, "webhook delivered");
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
        if attempt < max_attempts {
            tokio::time::sleep(retry_wait(attempt - 1, random_unit())).await;
        }
    }
    crate::sysmetrics::inc_webhook_delivery(false);
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("webhook failed")))
}

/// GOWA `webhookRetryLimit`: the upper bound of retry `retry` (0-based),
/// 1 s doubling to at most 1 min.
fn retry_limit(retry: u32) -> Duration {
    (Duration::from_secs(1) * (1u32 << retry.min(6))).min(MAX_RETRY_DELAY)
}

/// GOWA `webhookRetryDelay` (v10.4.0 equal jitter): half the limit is fixed,
/// the other half scaled by `unit` (`0..1`), so each URL backs off on its own.
fn retry_wait(retry: u32, unit: f64) -> Duration {
    let half = retry_limit(retry) / 2;
    half + half.mul_f64(unit.clamp(0.0, 1.0))
}

/// GOWA `webhookDeliveryBudget`: every attempt's timeout plus every maximum
/// wait, the deadline for one URL (65 s with the defaults).
fn delivery_budget(max_attempts: u32, timeout: Duration) -> Duration {
    let attempts = max_attempts.max(1);
    (0..attempts - 1).fold(timeout * attempts, |budget, retry| {
        budget + retry_limit(retry)
    })
}

fn random_unit() -> f64 {
    (uuid::Uuid::new_v4().as_u128() >> 64) as f64 / u64::MAX as f64
}

/// Hex HMAC-SHA256 of `<timestamp>.<body>` with `secret` (`X-Webhook-Signature-256`).
pub fn sign_timestamped(timestamp: i64, body: &[u8], secret: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// Hex HMAC-SHA256 of `body` with `secret`.
pub fn sign(body: &[u8], secret: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// Empty allow-list means every event.
pub fn event_allowed(allowed: &[String], event: &str) -> bool {
    let mut list = allowed
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
        .peekable();
    if list.peek().is_none() {
        // GOWA v10.10.0: `device.qr` must be listed explicitly.
        return !event.eq_ignore_ascii_case(crate::events::DEVICE_QR);
    }
    list.any(|e| e.eq_ignore_ascii_case(event))
}

/// GOWA `MatchesIgnoredJID`: exact match, or suffix match for `@...` patterns.
pub fn matches_ignored_jid(jid: &str, ignore: &[String]) -> bool {
    if jid.is_empty() {
        return false;
    }
    ignore
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .any(|p| {
            if p.starts_with('@') {
                jid.ends_with(p)
            } else {
                jid == p
            }
        })
}

fn jid_ignored(ignore: &[String], envelope: &Map<String, Value>) -> bool {
    if ignore.is_empty() {
        return false;
    }
    let Some(Value::Object(payload)) = envelope.get("payload") else {
        return false;
    };
    IDENTITY_KEYS.iter().any(|key| {
        payload
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|jid| matches_ignored_jid(jid, ignore))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn retry_waits_use_equal_jitter() {
        // GOWA v10.4.0: windows 0.5–1, 1–2, 2–4, 4–8 s, … capped at 30–60 s.
        let secs = |retry, unit| retry_wait(retry, unit).as_secs_f64();
        assert_eq!((secs(0, 0.0), secs(0, 1.0)), (0.5, 1.0));
        assert_eq!((secs(1, 0.0), secs(1, 1.0)), (1.0, 2.0));
        assert_eq!((secs(3, 0.0), secs(3, 1.0)), (4.0, 8.0));
        assert_eq!((secs(6, 0.0), secs(6, 1.0)), (30.0, 60.0));
        assert_eq!((secs(19, 0.0), secs(19, 1.0)), (30.0, 60.0));
        let u = random_unit();
        assert!((0.0..=1.0).contains(&u));
    }

    #[test]
    fn delivery_budget_matches_gowa() {
        // Five 10 s timeouts plus maximum waits of 1, 2, 4 and 8 s.
        let ten = Duration::from_secs(10);
        assert_eq!(delivery_budget(5, ten), Duration::from_secs(65));
        assert_eq!(delivery_budget(1, ten), ten);
        assert_eq!(delivery_budget(0, ten), ten);
    }

    #[test]
    fn signature_matches_known_vector() {
        // echo -n '{"a":1}' | openssl dgst -sha256 -hmac secret
        assert_eq!(
            sign(br#"{"a":1}"#, "secret"),
            "aa9e2e3575f5d7098b6caccd790888c36d5fdb63342a73bada2d6a51747a8494"
        );
    }

    fn dispatcher() -> Dispatcher {
        Dispatcher::new(WebhookConfig {
            urls: vec!["https://global".into()],
            secret: "g".into(),
            events: vec!["message".into()],
            ignore_jids: vec![],
            insecure_skip_verify: false,
            merge_global: false,
            ..Default::default()
        })
        .unwrap()
    }

    fn envelope(chat: &str) -> Map<String, Value> {
        let Value::Object(map) = json!({"event": "message", "payload": {"chat_id": chat}}) else {
            unreachable!()
        };
        map
    }

    fn summary(legs: &[Target]) -> Vec<(Vec<String>, String)> {
        legs.iter()
            .map(|t| (t.urls.clone(), t.secret.clone()))
            .collect()
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn merge_global_adds_global_leg() {
        let mut d = dispatcher();
        d.config.urls = s(&["https://global", "https://shared"]);
        let hook = DeviceWebhook {
            webhook_url: Some("https://shared".into()),
            webhook_secret: "dev".into(),
            ..Default::default()
        };
        let env = envelope("1@s.whatsapp.net");
        // Off: the device URL replaces the global ones.
        assert_eq!(
            summary(&d.legs("message", &env, &hook)),
            [(s(&["https://shared"]), "dev".to_owned())]
        );

        d.config.merge_global = true;
        // Global leg keeps the global secret; the shared URL is hit once.
        assert_eq!(
            summary(&d.legs("message", &env, &hook)),
            [
                (s(&["https://shared"]), "dev".to_owned()),
                (s(&["https://global"]), "g".to_owned()),
            ]
        );
        // Device filter drops the event: the shared URL still gets it as a
        // global target.
        let filtered = DeviceWebhook {
            webhook_events: "message.ack".into(),
            ..hook.clone()
        };
        assert_eq!(
            summary(&d.legs("message", &env, &filtered)),
            [(s(&["https://global", "https://shared"]), "g".to_owned())]
        );
        // Global filter drops the event: device leg only.
        let ack_only = DeviceWebhook {
            webhook_events: "group.info".into(),
            ..hook.clone()
        };
        assert_eq!(
            summary(&d.legs("group.info", &env, &ack_only)),
            [(s(&["https://shared"]), "dev".to_owned())]
        );
        // No device URL: plain global delivery, no duplicate leg.
        assert_eq!(
            summary(&d.legs("message", &env, &DeviceWebhook::default())),
            [(s(&["https://global", "https://shared"]), "g".to_owned())]
        );
        // The JID ignore list applies to both legs.
        d.config.ignore_jids = s(&["@g.us"]);
        assert!(d.legs("message", &envelope("1@g.us"), &hook).is_empty());
    }

    #[test]
    fn device_without_url_uses_global() {
        let d = dispatcher();
        let hook = DeviceWebhook {
            webhook_secret: "dev".into(),
            ..Default::default()
        };
        assert_eq!(d.target(&hook).urls, vec!["https://global"]);
        assert_eq!(d.target(&hook).secret, "g");
    }

    #[test]
    fn device_url_overrides_with_fallbacks() {
        let d = dispatcher();
        let mut hook = DeviceWebhook {
            webhook_url: Some("https://dev".into()),
            ..Default::default()
        };
        let t = d.target(&hook);
        assert_eq!(
            (t.urls, t.secret, t.events),
            (
                vec!["https://dev".to_owned()],
                "g".to_owned(),
                vec!["message".to_owned()]
            )
        );
        hook.webhook_secret = "s".into();
        hook.webhook_events = "message.ack, group.info".into();
        hook.webhook_insecure_skip_verify = true;
        let t = d.target(&hook);
        assert_eq!(t.secret, "s");
        assert_eq!(t.events, vec!["message.ack", "group.info"]);
        assert!(t.insecure_skip_verify);
    }

    #[test]
    fn empty_allow_list_allows_all() {
        assert!(event_allowed(&[], "message"));
        assert!(event_allowed(&[" ".into()], "message"));
        // GOWA v10.10.0: `device.qr` is excluded unless explicitly listed.
        assert!(!event_allowed(&[], "device.qr"));
        assert!(event_allowed(&["device.qr".into()], "device.qr"));
        assert!(event_allowed(&["DEVICE.QR".into()], "device.qr"));
    }

    #[test]
    fn allow_list_is_case_insensitive() {
        let list = vec!["Message".to_owned(), " message.ack ".to_owned()];
        assert!(event_allowed(&list, "message"));
        assert!(event_allowed(&list, "message.ack"));
        assert!(!event_allowed(&list, "group.info"));
    }

    #[test]
    fn ignore_wildcard_and_exact() {
        let ignore = vec!["@g.us".to_owned(), "628@s.whatsapp.net".to_owned()];
        assert!(matches_ignored_jid("123@g.us", &ignore));
        assert!(matches_ignored_jid("628@s.whatsapp.net", &ignore));
        assert!(!matches_ignored_jid("629@s.whatsapp.net", &ignore));
        assert!(!matches_ignored_jid("", &ignore));
    }

    #[test]
    fn ignore_checks_nested_payload() {
        let env = json!({"event": "message", "payload": {"chat_id": "1@g.us"}});
        let Value::Object(map) = env else {
            unreachable!()
        };
        assert!(jid_ignored(&["@g.us".into()], &map));
        assert!(!jid_ignored(&["@lid".into()], &map));
    }
}
