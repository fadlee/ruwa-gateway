//! `ruwa waha` session settings: the WAHA `SessionConfig` (JSON) and whether
//! the session starts with the server. Rows are keyed by device slot and go
//! away with the slot (`ON DELETE CASCADE`).

use diesel::prelude::*;

use super::Db;

diesel::table! {
    waha_sessions (device_id) {
        device_id -> Text,
        config -> Text,
        autostart -> Nullable<Bool>,
        updated_at -> BigInt,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable, Insertable)]
#[diesel(table_name = waha_sessions)]
pub struct WahaSessionRecord {
    pub device_id: String,
    /// WAHA `SessionConfig` as JSON (`{}` when unset).
    pub config: String,
    /// `None` until WAHA starts or stops the session.
    pub autostart: Option<bool>,
    pub updated_at: i64,
}

#[derive(Clone)]
pub struct WahaSessionStore {
    db: Db,
}

impl WahaSessionStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub async fn all(&self) -> anyhow::Result<Vec<WahaSessionRecord>> {
        self.db
            .run(|c| {
                waha_sessions::table
                    .select(WahaSessionRecord::as_select())
                    .load(c)
            })
            .await
    }

    pub async fn get(&self, device_id: &str) -> anyhow::Result<Option<WahaSessionRecord>> {
        let id = device_id.to_owned();
        self.db
            .run(move |c| {
                waha_sessions::table
                    .find(id)
                    .select(WahaSessionRecord::as_select())
                    .first(c)
                    .optional()
            })
            .await
    }

    /// Store the session config, keeping `autostart`.
    pub async fn set_config(&self, device_id: &str, config: &str, now: i64) -> anyhow::Result<()> {
        let record = WahaSessionRecord {
            device_id: device_id.to_owned(),
            config: config.to_owned(),
            autostart: None,
            updated_at: now,
        };
        let config = config.to_owned();
        self.db
            .run(move |c| {
                diesel::insert_into(waha_sessions::table)
                    .values(&record)
                    .on_conflict(waha_sessions::device_id)
                    .do_update()
                    .set((
                        waha_sessions::config.eq(config),
                        waha_sessions::updated_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    /// Record whether the session starts with the server, keeping the config.
    pub async fn set_autostart(&self, device_id: &str, on: bool, now: i64) -> anyhow::Result<()> {
        let record = WahaSessionRecord {
            device_id: device_id.to_owned(),
            config: "{}".to_owned(),
            autostart: Some(on),
            updated_at: now,
        };
        self.db
            .run(move |c| {
                diesel::insert_into(waha_sessions::table)
                    .values(&record)
                    .on_conflict(waha_sessions::device_id)
                    .do_update()
                    .set((
                        waha_sessions::autostart.eq(Some(on)),
                        waha_sessions::updated_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::registry::{DeviceRecord, Registry};

    #[tokio::test]
    async fn config_and_autostart_are_independent_and_cascade() {
        let db = Db::open(":memory:").unwrap();
        let registry = Registry::new(db.clone());
        registry
            .insert(DeviceRecord::new("s1", "s1", 1))
            .await
            .unwrap();
        let store = WahaSessionStore::new(db);
        assert_eq!(store.get("s1").await.unwrap(), None);

        store.set_autostart("s1", true, 2).await.unwrap();
        store
            .set_config("s1", r#"{"debug":true}"#, 3)
            .await
            .unwrap();
        let row = store.get("s1").await.unwrap().unwrap();
        assert_eq!(row.autostart, Some(true));
        assert_eq!(row.config, r#"{"debug":true}"#);

        store.set_autostart("s1", false, 4).await.unwrap();
        let row = store.get("s1").await.unwrap().unwrap();
        assert_eq!(row.autostart, Some(false));
        assert_eq!(row.config, r#"{"debug":true}"#);

        registry.delete("s1").await.unwrap();
        assert_eq!(store.get("s1").await.unwrap(), None);
    }
}
