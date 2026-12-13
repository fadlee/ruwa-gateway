//! Group info & joined-groups listing matching GOWA v10 snake_case schemas.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{BATCH_LIMIT, group_jid, group_required};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::{chat::format_go_time, send::must_login},
    wa::{
        Jid,
        sdk::{GroupLookupResult, GroupMetadata},
    },
};

fn jid_str(j: &Option<Jid>) -> String {
    j.as_ref().map(|j| j.to_string()).unwrap_or_default()
}

/// GOWA v10 `GET /group/info` snake_case object (roster fetched separately
/// via `GET /group/participants`).
fn group_info_json(meta: &GroupMetadata) -> Value {
    let ephemeral = meta.ephemeral.as_ref().and_then(|e| e.expiration);
    let participant_count = meta
        .participant_count
        .unwrap_or(meta.participants.len() as u32);
    let admin_count = meta
        .participants
        .iter()
        .filter(|p| p.is_admin() || p.is_super_admin())
        .count() as u32;
    json!({
        "jid": meta.id.to_string(),
        "name": meta.subject.clone().unwrap_or_default(),
        "topic": meta.description.clone().unwrap_or_default(),
        "owner_jid": jid_str(&meta.creator),
        "owner_pn": jid_str(&meta.creator_pn),
        "created_at": format_go_time(meta.creation_time.unwrap_or(0) as i64),
        "participant_count": participant_count,
        "admin_count": admin_count,
        "is_locked": meta.is_locked,
        "is_announce": meta.is_announcement,
        "is_ephemeral": meta.ephemeral.is_some(),
        "disappearing_timer": ephemeral.unwrap_or(0),
        "is_join_approval_required": meta.membership_approval,
        "member_add_mode": meta.member_add_mode.map(|m| m.as_str()).unwrap_or_default(),
        "addressing_mode": meta.addressing_mode.as_str(),
        "is_parent": meta.is_parent_group,
        "linked_parent_jid": jid_str(&meta.parent_group_jid),
        "is_default_sub_group": meta.is_default_sub_group,
        "is_suspended": meta.is_suspended,
    })
}

/// GOWA v10 `GET /user/my/groups` summary row.
fn group_summary_json(jid: &Jid, name: &str, participant_count: u32, created_at: i64) -> Value {
    json!({
        "jid": jid.to_string(),
        "name": name,
        "participant_count": participant_count,
        "created_at": format_go_time(created_at),
    })
}

pub async fn info(
    device: &DeviceInstance,
    group_id: &str,
    account_validation: bool,
) -> ApiResult<Value> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id, account_validation).await?;
    let meta = client
        .groups()
        .fetch_metadata(&group)
        .await
        .map_err(ApiError::internal)?;
    Ok(group_info_json(&meta))
}

/// `GET /user/my/groups` (GOWA v10): returns group summaries (`jid`, `name`,
/// `participant_count`, `created_at`). Pagination is applied by the HTTP route.
pub async fn my_groups(device: &DeviceInstance) -> ApiResult<Vec<Value>> {
    let client = must_login(device)?;
    let overviews = client
        .groups()
        .list_participating()
        .await
        .map_err(ApiError::internal)?;
    let ids: Vec<Jid> = overviews.iter().map(|o| o.id.clone()).collect();
    let mut found: Vec<GroupMetadata> = Vec::new();
    let mut truncated: HashMap<String, u32> = HashMap::new();
    for chunk in ids.chunks(BATCH_LIMIT) {
        let results = client
            .groups()
            .fetch_metadata_batch(chunk)
            .await
            .map_err(ApiError::internal)?;
        for r in results {
            match r {
                GroupLookupResult::Found(meta) => found.push(*meta),
                GroupLookupResult::Truncated {
                    id,
                    participant_count,
                } => {
                    truncated.insert(id.to_string(), participant_count);
                }
                _ => {}
            }
        }
    }
    let mut data: Vec<Value> = found
        .iter()
        .map(|meta| {
            let count = meta
                .participant_count
                .unwrap_or(meta.participants.len() as u32);
            group_summary_json(
                &meta.id,
                meta.subject.as_deref().unwrap_or_default(),
                count,
                meta.creation_time.unwrap_or(0) as i64,
            )
        })
        .collect();
    for o in &overviews {
        if let Some(count) = truncated.get(&o.id.to_string()) {
            data.push(group_summary_json(
                &o.id,
                o.subject.as_deref().unwrap_or_default(),
                *count,
                0,
            ));
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_info_uses_v10_snake_case_fields() {
        let mut meta = GroupMetadata::new("1203@g.us".parse().unwrap());
        meta.subject = Some("Team".into());
        meta.is_locked = true;
        meta.creation_time = Some(1_700_000_000);
        meta.participant_count = Some(42);
        meta.is_suspended = true;
        let v = group_info_json(&meta);
        assert_eq!(v["jid"], "1203@g.us");
        assert_eq!(v["name"], "Team");
        assert_eq!(v["is_locked"], true);
        assert_eq!(v["created_at"], "2023-11-14T22:13:20Z");
        assert_eq!(v["participant_count"], 42);
        assert_eq!(v["is_suspended"], true);
        assert!(v.get("Participants").is_none());
        assert_eq!(v.as_object().unwrap().len(), 19);
    }

    #[test]
    fn group_summary_shape() {
        let jid: Jid = "1203@g.us".parse().unwrap();
        let v = group_summary_json(&jid, "Operasional", 42, 1_700_000_000);
        assert_eq!(v["jid"], "1203@g.us");
        assert_eq!(v["name"], "Operasional");
        assert_eq!(v["participant_count"], 42);
        assert_eq!(v["created_at"], "2023-11-14T22:13:20Z");
        assert_eq!(v.as_object().unwrap().len(), 4);
    }
}
