//! Device lifecycle (`device.*`) webhook payloads and envelopes.

use serde_json::{Map, Value, json};

use super::rfc3339;

/// whatsmeow `TempBanReason` descriptions.
pub fn temp_ban_reason(code: i32) -> &'static str {
    match code {
        101 => "you sent too many messages to people who don't have you in their address books",
        102 => "too many people blocked you",
        103 => "you created too many groups with people who don't have you in their address books",
        104 => "you sent the same message to too many people",
        106 => "you sent too many messages to a broadcast list",
        _ => "you may have violated the terms of service (unknown error)",
    }
}

/// GOWA `temporaryBanPayload`.
/// `device.reachout_timelock` payload (GOWA `reachoutTimelockPayload`);
/// `enforcement_type` and `ends_at` are omitted when empty.
pub fn reachout_timelock_payload(
    is_active: bool,
    enforcement_type: &str,
    ends_at: Option<i64>,
) -> Value {
    let mut v = json!({ "is_active": is_active });
    if !enforcement_type.is_empty() {
        v["enforcement_type"] = enforcement_type.into();
    }
    if let Some(at) = ends_at {
        v["ends_at"] = rfc3339(at).into();
    }
    v
}

pub fn temporary_ban_payload(code: i32, expire_secs: i64, now: i64) -> Value {
    let mut v = json!({
        "code": code,
        "reason": temp_ban_reason(code),
        "expires_in_seconds": expire_secs,
    });
    if expire_secs > 0 {
        v["expires_at"] = rfc3339(now + expire_secs).into();
    }
    v
}

/// whatsmeow's `ConnectFailureReason` descriptions, which GOWA forwards.
pub fn connect_failure_reason(code: i32) -> &'static str {
    match code {
        401 => "logged out from another device",
        402 => "account temporarily banned",
        403 => "primary device was logged out",
        406 => "logged out for unknown reason",
        405 => "client is out of date",
        409 => "client user agent was rejected",
        413 => "messenger crypto auth token has expired",
        414 => "messenger crypto auth token is invalid",
        _ => "unknown error",
    }
}

/// GOWA v10 `device.*` envelope: carries `device_id` (REST slot ID),
/// `timestamp`, and `device_jid` when the account JID is known. No `session_id`.
pub fn device_envelope(
    event: &str,
    device_id: &str,
    device_jid: Option<&str>,
    payload: Value,
    now: i64,
) -> Map<String, Value> {
    let mut env = Map::new();
    env.insert("event".into(), event.into());
    env.insert("payload".into(), payload);
    env.insert("timestamp".into(), rfc3339(now).into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    if let Some(jid) = device_jid.filter(|j| !j.is_empty()) {
        env.insert("device_jid".into(), jid.into());
    }
    env
}

pub fn logged_out_payload(code: i32, on_connect: bool) -> Value {
    json!({
        "code": code,
        "reason": connect_failure_reason(code),
        "on_connect": on_connect,
    })
}

pub fn paired_payload(
    jid: &str,
    lid: Option<&str>,
    platform: Option<&str>,
    business_name: Option<&str>,
) -> Value {
    let mut v = json!({ "jid": jid });
    if let Some(l) = lid.filter(|s| !s.is_empty()) {
        v["lid"] = l.into();
    }
    if let Some(p) = platform.filter(|s| !s.is_empty()) {
        v["platform"] = p.into();
    }
    if let Some(b) = business_name.filter(|s| !s.is_empty()) {
        v["business_name"] = b.into();
    }
    v
}

pub fn disconnected_payload(reason: &str, auto_reconnect: bool) -> Value {
    json!({
        "reason": reason,
        "auto_reconnect": auto_reconnect,
    })
}

/// WhatsApp refused the connection with a code GOWA does not handle.
pub fn connect_failure_payload(code: i32, message: Option<&str>) -> Value {
    let mut v = disconnected_payload("connect_failure", false);
    v["code"] = code.into();
    if let Some(message) = message.filter(|m| !m.is_empty()) {
        v["message"] = message.into();
    }
    v
}

/// Monotonic sequence number (milliseconds since epoch) for `device.qr` and
/// `device.paired` (GOWA v10.10.0).
pub fn next_device_sequence() -> i64 {
    use std::sync::atomic::{AtomicI64, Ordering};
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut prev = LAST.load(Ordering::Relaxed);
    loop {
        let next = now_ms.max(prev + 1);
        match LAST.compare_exchange_weak(prev, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(cur) => prev = cur,
        }
    }
}

/// `device.qr` payload (GOWA v10.10.0).
pub fn qr_payload(
    status: &str,
    sequence: i64,
    qr_code: Option<&str>,
    expires_in_secs: Option<u64>,
    now: i64,
) -> Value {
    let mut v = json!({
        "status": status,
        "sequence": sequence,
    });
    if status == "code" {
        if let Some(code) = qr_code {
            v["qr_code"] = code.into();
        }
        if let Some(secs) = expires_in_secs {
            v["expires_in_seconds"] = secs.into();
            v["expires_at"] = rfc3339(now + secs as i64).into();
        }
    }
    v
}
