//! Device registry (GOWA `DeviceRecord` + `DeviceWebhookConfig`).

use std::collections::BTreeMap;

use diesel::prelude::*;

use super::Db;

diesel::table! {
    devices (device_id) {
        device_id -> Text,
        storage_key -> Text,
        display_name -> Text,
        jid -> Text,
        webhook_url -> Nullable<Text>,
        webhook_secret -> Text,
        webhook_events -> Text,
        webhook_insecure_skip_verify -> Bool,
        created_at -> BigInt,
        updated_at -> BigInt,
        proxy_url -> Text,
        webhook_headers -> Text,
        is_business -> Bool,
        last_paired_jid -> Text,
        paired_at -> BigInt,
        api_key_hash -> Text,
        api_key_scopes -> Text,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable, Insertable)]
#[diesel(table_name = devices)]
pub struct DeviceRecord {
    pub device_id: String,
    pub storage_key: String,
    pub display_name: String,
    pub jid: String,
    pub webhook_url: Option<String>,
    pub webhook_secret: String,
    pub webhook_events: String,
    pub webhook_insecure_skip_verify: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub proxy_url: String,
    pub webhook_headers: String,
    /// GOWA v10.6.0: the paired account is a WhatsApp Business account.
    pub is_business: bool,
    /// Last paired account, kept on logout. For send pacing only: never
    /// restore a session from it.
    pub last_paired_jid: String,
    /// When `last_paired_jid` was first paired with this slot.
    pub paired_at: i64,
    /// SHA-256 hex digest of the active Device API key (empty when unset).
    pub api_key_hash: String,
    /// JSON array of granted Device API scopes (empty when unset).
    pub api_key_scopes: String,
}

/// Per-device webhook settings as the API exposes them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeviceWebhook {
    pub webhook_url: Option<String>,
    pub webhook_secret: String,
    pub webhook_events: String,
    pub webhook_insecure_skip_verify: bool,
    #[serde(default)]
    pub webhook_headers: BTreeMap<String, String>,
}

impl DeviceRecord {
    pub fn new(device_id: &str, storage_key: &str, now: i64) -> Self {
        Self {
            device_id: device_id.to_owned(),
            storage_key: storage_key.to_owned(),
            display_name: String::new(),
            jid: String::new(),
            webhook_url: None,
            webhook_secret: String::new(),
            webhook_events: String::new(),
            webhook_insecure_skip_verify: false,
            created_at: now,
            updated_at: now,
            proxy_url: String::new(),
            webhook_headers: "{}".to_owned(),
            is_business: false,
            last_paired_jid: String::new(),
            paired_at: 0,
            api_key_hash: String::new(),
            api_key_scopes: String::new(),
        }
    }

    pub fn webhook(&self) -> DeviceWebhook {
        let webhook_headers = serde_json::from_str(&self.webhook_headers).unwrap_or_default();
        DeviceWebhook {
            webhook_url: self.webhook_url.clone(),
            webhook_secret: self.webhook_secret.clone(),
            webhook_events: self.webhook_events.clone(),
            webhook_insecure_skip_verify: self.webhook_insecure_skip_verify,
            webhook_headers,
        }
    }
}

#[derive(Clone)]
pub struct Registry {
    db: Db,
}

impl Registry {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub async fn all(&self) -> anyhow::Result<Vec<DeviceRecord>> {
        self.db
            .run(|c| {
                devices::table
                    .order(devices::created_at.asc())
                    .select(DeviceRecord::as_select())
                    .load(c)
            })
            .await
    }

    pub async fn insert(&self, record: DeviceRecord) -> anyhow::Result<()> {
        self.db
            .run(move |c| {
                diesel::insert_into(devices::table)
                    .values(&record)
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn set_api_key(
        &self,
        device_id: &str,
        hash: &str,
        scopes: &[String],
        now: i64,
    ) -> anyhow::Result<()> {
        let id = device_id.to_owned();
        let hash = hash.to_owned();
        let scopes_json = serde_json::to_string(scopes)?;
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(id))
                    .set((
                        devices::api_key_hash.eq(hash),
                        devices::api_key_scopes.eq(scopes_json),
                        devices::updated_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn clear_api_key(&self, device_id: &str, now: i64) -> anyhow::Result<()> {
        let id = device_id.to_owned();
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(id))
                    .set((
                        devices::api_key_hash.eq(""),
                        devices::api_key_scopes.eq(""),
                        devices::updated_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn delete(&self, device_id: &str) -> anyhow::Result<bool> {
        let id = device_id.to_owned();
        let n = self
            .db
            .run(move |c| diesel::delete(devices::table.find(id)).execute(c))
            .await?;
        Ok(n > 0)
    }

    pub async fn set_identity(
        &self,
        device_id: &str,
        jid: &str,
        display_name: &str,
        now: i64,
    ) -> anyhow::Result<()> {
        let (id, jid, name) = (
            device_id.to_owned(),
            jid.to_owned(),
            display_name.to_owned(),
        );
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(&id))
                    .set((
                        devices::jid.eq(jid),
                        devices::display_name.eq(name),
                        devices::updated_at.eq(now),
                    ))
                    .execute(c)?;
                // Another number starts its pacing age over; the same one
                // keeps it across logouts.
                diesel::update(devices::table.find(&id))
                    .filter(devices::jid.ne(""))
                    .filter(devices::jid.ne(devices::last_paired_jid))
                    .set((
                        devices::last_paired_jid.eq(devices::jid),
                        devices::paired_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    /// Record whether the paired account is a business account.
    pub async fn set_business(&self, device_id: &str, is_business: bool) -> anyhow::Result<()> {
        let id = device_id.to_owned();
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(id))
                    .set(devices::is_business.eq(is_business))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn set_webhook(
        &self,
        device_id: &str,
        hook: DeviceWebhook,
        now: i64,
    ) -> anyhow::Result<()> {
        let id = device_id.to_owned();
        let headers_json =
            serde_json::to_string(&hook.webhook_headers).unwrap_or_else(|_| "{}".to_owned());
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(id))
                    .set((
                        devices::webhook_url.eq(hook.webhook_url),
                        devices::webhook_secret.eq(hook.webhook_secret),
                        devices::webhook_events.eq(hook.webhook_events),
                        devices::webhook_insecure_skip_verify.eq(hook.webhook_insecure_skip_verify),
                        devices::webhook_headers.eq(headers_json),
                        devices::updated_at.eq(now),
                    ))
                    .execute(c)
            })
            .await?;
        Ok(())
    }

    pub async fn set_proxy(
        &self,
        device_id: &str,
        proxy_url: &str,
        now: i64,
    ) -> anyhow::Result<()> {
        let id = device_id.to_owned();
        let proxy = proxy_url.to_owned();
        self.db
            .run(move |c| {
                diesel::update(devices::table.find(id))
                    .set((devices::proxy_url.eq(proxy), devices::updated_at.eq(now)))
                    .execute(c)
            })
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn roundtrip() {
        let reg = Registry::new(Db::open(":memory:").unwrap());
        reg.insert(DeviceRecord::new("a", "a", 1)).await.unwrap();
        reg.insert(DeviceRecord::new("b", "b", 2)).await.unwrap();
        reg.set_identity("a", "628@s.whatsapp.net", "Me", 3)
            .await
            .unwrap();
        let hook = DeviceWebhook {
            webhook_url: Some("https://x".into()),
            webhook_secret: "s".into(),
            webhook_events: "message".into(),
            webhook_insecure_skip_verify: true,
            webhook_headers: BTreeMap::from([("X-Key".into(), "val".into())]),
        };
        reg.set_webhook("b", hook.clone(), 4).await.unwrap();

        let all = reg.all().await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].jid, "628@s.whatsapp.net");
        assert_eq!(all[1].webhook(), hook);
        let age = async || {
            let a = reg.all().await.unwrap().remove(0);
            (a.last_paired_jid, a.paired_at)
        };
        assert_eq!(age().await, ("628@s.whatsapp.net".into(), 3));
        // Logging out and pairing the same number again keeps its age.
        for (jid, now) in [("", 5), ("628@s.whatsapp.net", 6)] {
            reg.set_identity("a", jid, "", now).await.unwrap();
            assert_eq!(age().await, ("628@s.whatsapp.net".into(), 3));
        }
        reg.set_identity("a", "629@s.whatsapp.net", "", 7)
            .await
            .unwrap();
        assert_eq!(age().await, ("629@s.whatsapp.net".into(), 7));

        assert!(reg.delete("a").await.unwrap());
        assert!(!reg.delete("a").await.unwrap());
        assert!(reg.insert(DeviceRecord::new("b", "b2", 5)).await.is_err());
    }
}
