//! Group info & joined-groups listing matching GOWA v10 snake_case schemas.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{
    BATCH_LIMIT, GroupParticipant, group_jid, group_required, participants::participant_view,
    phone_jid,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    http::pagination::{Page, paginate},
    usecase::{chat::format_go_time, send::must_login},
    wa::{
        Jid,
        sdk::{
            GroupLookupResult, GroupMetadata, GroupParticipant as SdkParticipant, prelude::Client,
        },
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

pub async fn info(device: &DeviceInstance, group_id: &str) -> ApiResult<Value> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id).await?;
    let meta = client
        .groups()
        .fetch_metadata(&group)
        .await
        .map_err(ApiError::internal)?;
    Ok(group_info_json(&meta))
}

/// `GET /user/my/groups` query (GOWA `MyListGroupsRequest`).
#[derive(Debug, Default, Clone)]
pub struct MyGroupsRequest {
    pub search: String,
    /// v10.8.0: add each listed group's members (no display names).
    pub participants: bool,
    pub limit: i64,
    pub offset: i64,
}

struct Joined {
    jid: Jid,
    name: String,
    participant_count: u32,
    created_at: i64,
    members: Vec<SdkParticipant>,
}

/// `GET /user/my/groups` (GOWA `MyListGroups`): group summaries filtered by
/// name or JID, sorted by name (case-insensitive) then JID, one page of
/// them; with `participants`, the page's members are attached.
pub async fn my_groups(device: &DeviceInstance, req: MyGroupsRequest) -> ApiResult<Page<Value>> {
    let client = must_login(device)?;
    let overviews = client
        .groups()
        .list_participating()
        .await
        .map_err(ApiError::internal)?;
    let ids: Vec<Jid> = overviews.iter().map(|o| o.id.clone()).collect();
    let mut joined: Vec<Joined> = Vec::new();
    let mut truncated: HashMap<String, u32> = HashMap::new();
    for chunk in ids.chunks(BATCH_LIMIT) {
        let results = client
            .groups()
            .fetch_metadata_batch(chunk)
            .await
            .map_err(ApiError::internal)?;
        for r in results {
            match r {
                GroupLookupResult::Found(meta) => {
                    let meta = *meta;
                    joined.push(Joined {
                        participant_count: meta
                            .participant_count
                            .unwrap_or(meta.participants.len() as u32),
                        jid: meta.id,
                        name: meta.subject.unwrap_or_default(),
                        created_at: meta.creation_time.unwrap_or(0) as i64,
                        members: meta.participants,
                    })
                }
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
    for o in &overviews {
        if let Some(count) = truncated.get(&o.id.to_string()) {
            joined.push(Joined {
                jid: o.id.clone(),
                name: o.subject.clone().unwrap_or_default(),
                participant_count: *count,
                created_at: 0,
                members: Vec::new(),
            });
        }
    }
    let joined = filter_and_sort(joined, &req.search);
    let page = paginate(joined, req.limit, req.offset);
    let mut data = Vec::with_capacity(page.data.len());
    for group in page.data {
        let mut row = group_summary_json(
            &group.jid,
            &group.name,
            group.participant_count,
            group.created_at,
        );
        if req.participants {
            row["participants"] = json!(member_rows(&client, &group.members).await);
        }
        data.push(row);
    }
    Ok(Page {
        data,
        pagination: page.pagination,
    })
}

fn filter_and_sort(mut joined: Vec<Joined>, search: &str) -> Vec<Joined> {
    let search = search.trim().to_lowercase();
    if !search.is_empty() {
        joined.retain(|g| {
            g.name.to_lowercase().contains(&search)
                || g.jid.to_string().to_lowercase().contains(&search)
        });
    }
    joined.sort_by(|a, b| {
        (a.name.to_lowercase(), a.jid.to_string()).cmp(&(b.name.to_lowercase(), b.jid.to_string()))
    });
    joined
}

/// GOWA `groupParticipantRows`: no display names (one WhatsApp query per
/// group otherwise).
async fn member_rows(client: &Client, members: &[SdkParticipant]) -> Vec<GroupParticipant> {
    let none = HashMap::new();
    let mut rows = Vec::with_capacity(members.len());
    for p in members {
        let phone = phone_jid(client, &p.jid, p.phone_number.as_ref()).await;
        rows.push(participant_view(p, phone.as_ref(), &none));
    }
    rows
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

#[cfg(test)]
mod listing_tests {
    use super::*;

    fn joined(jid: &str, name: &str) -> Joined {
        Joined {
            jid: jid.parse().unwrap(),
            name: name.into(),
            participant_count: 0,
            created_at: 0,
            members: Vec::new(),
        }
    }

    #[test]
    fn my_groups_filter_by_name_or_jid_and_sort_by_name() {
        let all = || {
            vec![
                joined("3@g.us", "beta"),
                joined("2@g.us", "Alpha"),
                joined("1@g.us", "alpha"),
                joined("120363@g.us", "Gamma"),
            ]
        };
        let order = |v: Vec<Joined>| v.iter().map(|g| g.jid.to_string()).collect::<Vec<_>>();
        assert_eq!(
            order(filter_and_sort(all(), "")),
            ["1@g.us", "2@g.us", "3@g.us", "120363@g.us"]
        );
        assert_eq!(
            order(filter_and_sort(all(), " ALPHA ")),
            ["1@g.us", "2@g.us"]
        );
        assert_eq!(order(filter_and_sort(all(), "120363")), ["120363@g.us"]);
    }
}
