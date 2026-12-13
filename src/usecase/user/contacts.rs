//! Contact list queries (`/user/my/contacts*`).

use serde_json::{Value, json};

use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    storage::chat::Contact,
    usecase::{names, send::must_login},
    wa::{Jid, Server},
};

pub(super) fn data_or_null(rows: Vec<Value>) -> Value {
    json!({ "data": if rows.is_empty() { Value::Null } else { Value::Array(rows) } })
}

/// `GET /user/my/contacts` (GOWA `MyListContacts`): the contact store with one
/// preferred display name each. GOWA iterates a Go map (random order); we sort.
pub async fn my_contacts(device: &DeviceInstance) -> ApiResult<Value> {
    must_login(device)?;
    let contacts = device
        .chats()
        .all_contacts(&device.storage_partition())
        .await
        .map_err(ApiError::internal)?;
    let rows = contacts
        .iter()
        .map(|c| json!({ "jid": c.jid, "name": names::preferred_contact_name(Some(c), "") }))
        .collect();
    Ok(data_or_null(rows))
}

/// whatsmeow `Jid.IsBot` for phone-number JIDs (Meta AI and friends).
pub(super) fn is_bot(jid: &Jid) -> bool {
    jid.server == Server::Pn
        && jid.device == 0
        && (jid.user.starts_with("1313555") || jid.user.starts_with("131655500"))
}

pub(super) fn non_blank(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then_some(value)
}

/// Person contacts keyed without device part, sorted by JID: phone-number and
/// LID keys only, no bots; of keys differing in the device part the bare key
/// wins, else the lowest device.
pub(super) fn person_contacts(contacts: &[Contact]) -> Vec<(String, &Contact)> {
    let mut chosen: std::collections::BTreeMap<String, (u16, &Contact)> = Default::default();
    for contact in contacts {
        let Ok(parsed) = contact.jid.parse::<Jid>() else {
            continue;
        };
        if !(parsed.server == Server::Pn || parsed.is_lid()) || is_bot(&parsed) {
            continue;
        }
        let key = parsed.to_non_ad().to_string();
        if chosen
            .get(&key)
            .is_none_or(|(device, _)| parsed.device < *device)
        {
            chosen.insert(key, (parsed.device, contact));
        }
    }
    chosen.into_iter().map(|(k, (_, c))| (k, c)).collect()
}

/// `GET /user/my/contacts/detailed` (GOWA `buildDetailedContacts`): person
/// contacts only (phone-number and LID keys, no bots), each name in its own
/// field and omitted when blank, `lid` only for a phone-number key the LID
/// store maps, one row per user (key without device part wins, else the lowest
/// device), sorted by `jid`.
pub async fn my_contacts_detailed(device: &DeviceInstance) -> ApiResult<Value> {
    let client = must_login(device)?;
    let contacts = device
        .chats()
        .all_contacts(&device.storage_partition())
        .await
        .map_err(ApiError::internal)?;
    let chosen = person_contacts(&contacts);
    let mut rows = Vec::with_capacity(chosen.len());
    for (key, c) in chosen {
        let mut row = serde_json::Map::new();
        row.insert("jid".into(), json!(key));
        if key.ends_with("@s.whatsapp.net")
            && let Ok(parsed) = key.parse::<Jid>()
            && let Ok(Some(entry)) = client.get_lid_pn_entry(&parsed).await
        {
            row.insert("lid".into(), json!(format!("{}@lid", entry.lid)));
        }
        for (field, value) in [
            ("full_name", &c.full_name),
            ("first_name", &c.first_name),
            ("push_name", &c.push_name),
            ("business_name", &c.business_name),
        ] {
            if let Some(v) = non_blank(value) {
                row.insert(field.into(), json!(v));
            }
        }
        rows.push(Value::Object(row));
    }
    Ok(data_or_null(rows))
}
