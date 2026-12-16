//! A small expiring map (WAHA keeps several `NodeCache`s per session).

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

pub struct TtlCache<V> {
    ttl: Duration,
    entries: Mutex<HashMap<String, (Instant, V)>>,
}

impl<V: Clone> TtlCache<V> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        let entries = self.entries.lock().expect("ttl cache");
        entries
            .get(key)
            .filter(|(at, _)| at.elapsed() < self.ttl)
            .map(|(_, v)| v.clone())
    }

    pub fn set(&self, key: &str, value: V) {
        let mut entries = self.entries.lock().expect("ttl cache");
        entries.retain(|_, (at, _)| at.elapsed() < self.ttl);
        entries.insert(key.to_owned(), (Instant::now(), value));
    }

    pub fn forget(&self, key: &str) {
        self.entries.lock().expect("ttl cache").remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires() {
        let cache = TtlCache::new(Duration::from_millis(0));
        cache.set("a", 1);
        assert_eq!(cache.get("a"), None);
        let cache = TtlCache::new(Duration::from_secs(60));
        cache.set("a", Some("x".to_owned()));
        assert_eq!(cache.get("a"), Some(Some("x".to_owned())));
        assert_eq!(cache.get("b"), None);
    }
}
