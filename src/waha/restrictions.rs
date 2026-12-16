//! Account restrictions WAHA reports under `me` and re-issues through
//! `session.status`: the reachout timelock (the cause of error 463) and the
//! new-chat message capping (`ReachoutTimelockTracker`,
//! `MessageCappingTracker`, `parseGowsReachoutTimelock`,
//! `parseMessageCapping`).

use serde_json::{Value, json};

use crate::wa::sdk::{NewChatMessageCapping, ReachoutTimelock};

/// WAHA `EnsureSeconds`: milliseconds become seconds.
fn ensure_seconds(t: i64) -> i64 {
    if t >= 1_000_000_000_000 { t / 1000 } else { t }
}

/// `ReachoutTimelockData`.
pub fn timelock_data(t: &ReachoutTimelock) -> Value {
    let ends = t
        .time_enforcement_ends
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|s| s.trim().parse::<i64>().ok())
        // GOWS (whatsmeow `omitzero`) leaves a zero end out.
        .filter(|t| *t != 0)
        .map(ensure_seconds);
    json!({
        "enforcementType": t.enforcement_type.as_deref().unwrap_or("DEFAULT"),
        "isActive": t.is_active == Some(true),
        "timeEnforcementEnds": ends,
    })
}

/// `MessageCappingData`; `totalQuota` is -1 for an account with no cap.
pub fn capping_data(c: &NewChatMessageCapping) -> Value {
    let ts = |t: Option<i64>| t.filter(|t| *t != 0).map(ensure_seconds);
    json!({
        "cappingStatus": c.capping_status.as_ref().map_or("NONE", |s| s.as_str()),
        "totalQuota": c.total_quota.map_or(-1, |q| q as i64),
        "usedQuota": c.used_quota.unwrap_or(0),
        "cycleStart": ts(c.cycle_start_timestamp),
        "cycleEnd": ts(c.cycle_end_timestamp),
        "mvStatus": c.mv_status.as_ref().map(|s| s.as_str()),
        "oteStatus": c.ote_status.as_ref().map(|s| s.as_str()),
    })
}

/// The latest known restrictions of a session.
#[derive(Debug, Default)]
pub struct Restrictions {
    timelock: Option<Value>,
    capping: Option<Value>,
    /// Bumped on every timelock change, so a stale expiry timer is a no-op.
    generation: u64,
    expiry: Option<tokio::task::AbortHandle>,
}

/// What a timelock update asks the caller to do.
#[derive(Debug, PartialEq)]
pub struct TimelockChange {
    pub data: Value,
    /// Expire it after this many ms (an active enforcement with an end).
    pub expire_in: Option<u64>,
    pub generation: u64,
}

impl Restrictions {
    pub fn timelock(&self) -> Option<Value> {
        self.timelock.clone()
    }

    pub fn capping(&self) -> Option<Value> {
        self.capping.clone()
    }

    /// `ReachoutTimelockTracker.update`: `None` when nothing changed. An
    /// inactive state is not stored while none has been seen.
    pub fn set_timelock(&mut self, data: Value, now_ms: i64) -> Option<TimelockChange> {
        let active = data["isActive"] == true;
        if !active && self.timelock.is_none() {
            return None;
        }
        if self.timelock.as_ref() == Some(&data) {
            return None;
        }
        self.stop();
        self.generation += 1;
        let expire_in = data["timeEnforcementEnds"]
            .as_i64()
            .filter(|_| active)
            .map(|ends| (ends * 1000 - now_ms).max(0) as u64);
        self.timelock = Some(data.clone());
        Some(TimelockChange {
            data,
            expire_in,
            generation: self.generation,
        })
    }

    /// The enforcement ended: the timelock turns inactive, unless it changed
    /// since the timer was set.
    pub fn expire(&mut self, generation: u64) -> Option<Value> {
        if generation != self.generation {
            return None;
        }
        let timelock = self.timelock.as_mut().filter(|t| t["isActive"] == true)?;
        timelock["isActive"] = false.into();
        self.generation += 1;
        self.expiry = None;
        Some(timelock.clone())
    }

    pub fn set_expiry(&mut self, handle: tokio::task::AbortHandle) {
        self.expiry = Some(handle);
    }

    /// Stop the expiry timer, keeping the last known state.
    pub fn stop(&mut self) {
        if let Some(h) = self.expiry.take() {
            h.abort();
        }
    }

    /// `MessageCappingTracker.update`: whether it changed.
    pub fn set_capping(&mut self, data: Value) -> bool {
        if self.capping.as_ref() == Some(&data) {
            return false;
        }
        self.capping = Some(data);
        true
    }

    /// What a plain WORKING status carries: an active timelock and a capping
    /// other than `NONE`.
    pub fn carry(&self) -> Option<Value> {
        let mut carry = serde_json::Map::new();
        if let Some(t) = self.timelock.as_ref().filter(|t| t["isActive"] == true) {
            carry.insert("reachoutTimelock".into(), t.clone());
        }
        if let Some(c) = self
            .capping
            .as_ref()
            .filter(|c| c["cappingStatus"] != "NONE")
        {
            carry.insert("messageCapping".into(), c.clone());
        }
        (!carry.is_empty()).then_some(Value::Object(carry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wa::sdk::CappingStatus;

    fn timelock(active: bool, ends: Option<i64>) -> Value {
        json!({"enforcementType": "RESTRICT_ALL_COMPANIONS", "isActive": active, "timeEnforcementEnds": ends})
    }

    #[test]
    fn parses_sdk_timelock() {
        let mut t = ReachoutTimelock::default();
        assert_eq!(
            timelock_data(&t),
            json!({"enforcementType": "DEFAULT", "isActive": false, "timeEnforcementEnds": null})
        );
        t.time_enforcement_ends = Some("0".into());
        assert!(timelock_data(&t)["timeEnforcementEnds"].is_null());
        t.enforcement_type = Some("BIZ_QUALITY".into());
        t.is_active = Some(true);
        t.time_enforcement_ends = Some("1784477333000".into());
        assert_eq!(
            timelock_data(&t),
            json!({"enforcementType": "BIZ_QUALITY", "isActive": true, "timeEnforcementEnds": 1784477333})
        );
    }

    #[test]
    fn parses_sdk_capping() {
        let mut c = NewChatMessageCapping::default();
        assert_eq!(
            capping_data(&c),
            json!({"cappingStatus": "NONE", "totalQuota": -1, "usedQuota": 0, "cycleStart": null, "cycleEnd": null, "mvStatus": null, "oteStatus": null})
        );
        c.capping_status = Some(CappingStatus::from("FIRST_WARNING"));
        c.total_quota = Some(1000);
        c.used_quota = Some(640);
        c.cycle_start_timestamp = Some(1782874800);
        c.cycle_end_timestamp = Some(1785553199);
        c.mv_status = Some("NOT_ELIGIBLE".into());
        c.ote_status = Some("ELIGIBLE".into());
        assert_eq!(
            capping_data(&c),
            json!({"cappingStatus": "FIRST_WARNING", "totalQuota": 1000, "usedQuota": 640, "cycleStart": 1782874800, "cycleEnd": 1785553199, "mvStatus": "NOT_ELIGIBLE", "oteStatus": "ELIGIBLE"})
        );
    }

    #[test]
    fn timelock_tracker_rules() {
        let mut r = Restrictions::default();
        // Inactive before any enforcement: kept null.
        assert!(r.set_timelock(timelock(false, None), 0).is_none());
        assert!(r.timelock().is_none());

        let change = r.set_timelock(timelock(true, Some(100)), 40_000).unwrap();
        assert_eq!(change.expire_in, Some(60_000));
        assert_eq!(
            r.carry(),
            Some(json!({"reachoutTimelock": timelock(true, Some(100))}))
        );
        // Duplicates are ignored.
        assert!(r.set_timelock(timelock(true, Some(100)), 0).is_none());

        // A stale timer does nothing; the current one lifts it.
        assert!(r.expire(change.generation - 1).is_none());
        assert_eq!(
            r.expire(change.generation),
            Some(timelock(false, Some(100)))
        );
        assert!(r.carry().is_none());
        assert!(
            r.expire(change.generation + 1).is_none(),
            "already inactive"
        );

        // Lifted by an event once one has been seen.
        r.set_timelock(timelock(true, None), 0).unwrap();
        let lifted = r.set_timelock(timelock(false, None), 0).unwrap();
        assert_eq!(lifted.expire_in, None);
    }

    #[test]
    fn capping_tracker_and_carry() {
        let mut r = Restrictions::default();
        let none = json!({"cappingStatus": "NONE"});
        assert!(r.set_capping(none.clone()));
        assert!(!r.set_capping(none));
        assert!(r.carry().is_none(), "NONE is not carried");
        let capped = json!({"cappingStatus": "CAPPED"});
        assert!(r.set_capping(capped.clone()));
        assert_eq!(r.carry(), Some(json!({"messageCapping": capped})));
    }
}
