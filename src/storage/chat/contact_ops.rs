//! Contact name cache queries (replacement for whatsmeow's contact store).

use diesel::{
    prelude::*,
    sql_types::{BigInt, Nullable, Text},
};

use super::{ChatStore, Contact, ContactName, contacts};

impl ChatStore {
    /// Upsert one name of a contact, leaving the others.
    pub async fn set_contact_name(
        &self,
        device: &str,
        jid: &str,
        name: ContactName,
    ) -> anyhow::Result<()> {
        let (device, jid) = (device.to_owned(), jid.to_owned());
        let now = crate::device::now();
        self.db
            .run(move |c| {
                let (first, full, push, business) = match &name {
                    ContactName::Saved { first, full } => (Some(first), Some(full), None, None),
                    ContactName::Push(p) => (None, None, Some(p), None),
                    ContactName::Business(b) => (None, None, None, Some(b)),
                };
                diesel::sql_query(
                    "INSERT INTO contacts (device_id, jid, first_name, full_name, push_name, business_name, updated_at)
                     VALUES (?, ?, COALESCE(?, ''), COALESCE(?, ''), COALESCE(?, ''), COALESCE(?, ''), ?)
                     ON CONFLICT (device_id, jid) DO UPDATE SET
                        first_name = COALESCE(?, first_name),
                        full_name = COALESCE(?, full_name),
                        push_name = COALESCE(?, push_name),
                        business_name = COALESCE(?, business_name),
                        updated_at = excluded.updated_at",
                )
                .bind::<Text, _>(&device)
                .bind::<Text, _>(&jid)
                .bind::<Nullable<Text>, _>(first)
                .bind::<Nullable<Text>, _>(full)
                .bind::<Nullable<Text>, _>(push)
                .bind::<Nullable<Text>, _>(business)
                .bind::<BigInt, _>(now)
                .bind::<Nullable<Text>, _>(first)
                .bind::<Nullable<Text>, _>(full)
                .bind::<Nullable<Text>, _>(push)
                .bind::<Nullable<Text>, _>(business)
                .execute(c)
            })
            .await?;
        Ok(())
    }

    /// Every stored contact of a device, sorted by JID.
    pub async fn all_contacts(&self, device: &str) -> anyhow::Result<Vec<Contact>> {
        let device = device.to_owned();
        self.db
            .run(move |c| {
                contacts::table
                    .filter(contacts::device_id.eq(&device))
                    .order(contacts::jid.asc())
                    .select(Contact::as_select())
                    .load(c)
            })
            .await
    }

    /// Contacts among `jids`, keyed by JID.
    pub async fn contacts(
        &self,
        device: &str,
        jids: Vec<String>,
    ) -> anyhow::Result<std::collections::HashMap<String, Contact>> {
        let device = device.to_owned();
        self.db
            .run(move |c| {
                let mut out = std::collections::HashMap::new();
                for batch in jids.chunks(500) {
                    let rows: Vec<Contact> = contacts::table
                        .filter(contacts::device_id.eq(&device))
                        .filter(contacts::jid.eq_any(batch))
                        .select(Contact::as_select())
                        .load(c)?;
                    out.extend(rows.into_iter().map(|r| (r.jid.clone(), r)));
                }
                Ok(out)
            })
            .await
    }
}
