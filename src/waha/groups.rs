//! Groups in `ruwa waha`, after the GOWS engine: REST answers carry
//! whatsmeow's `GroupInfo` / `GroupParticipant` JSON (PascalCase, as GOWS
//! passes them through), events the `group.v2.*` DTOs (`groups.gows.ts`).

use serde_json::{Value, json};

use super::ids;
use crate::{
    usecase::chat::format_go_time,
    wa::{
        Jid,
        sdk::{
            GroupMetadata, GroupParticipant, MembershipRequest, ParticipantChangeResponse,
            wacore::{
                stanza::groups::{GroupNotificationAction as A, GroupParticipantInfo},
                types::events::GroupUpdate,
            },
        },
    },
};

fn jid_or_empty(j: Option<&Jid>) -> String {
    j.map(ToString::to_string).unwrap_or_default()
}

fn go_time(secs: Option<u64>) -> String {
    format_go_time(secs.unwrap_or(0) as i64)
}

/// whatsmeow `types.GroupParticipant`.
pub fn participant_raw(p: &GroupParticipant) -> Value {
    let lid = p
        .lid
        .clone()
        .or_else(|| p.jid.is_lid().then(|| p.jid.clone()));
    let display_name = p
        .details
        .as_ref()
        .and_then(|d| d.display_name.as_deref())
        .unwrap_or_default();
    json!({
        "JID": p.jid.to_string(),
        "PhoneNumber": jid_or_empty(p.phone_number.as_ref()),
        "LID": jid_or_empty(lid.as_ref()),
        "IsAdmin": p.is_admin() || p.is_super_admin(),
        "IsSuperAdmin": p.is_super_admin(),
        "DisplayName": display_name,
        "Error": 0,
        "AddRequest": null,
    })
}

/// whatsmeow `types.GroupInfo` (with GOWS's share-history mode).
pub fn group_info(meta: &GroupMetadata) -> Value {
    let expiration = meta
        .ephemeral
        .as_ref()
        .and_then(|e| e.expiration)
        .unwrap_or(0);
    json!({
        "JID": meta.id.to_string(),
        "OwnerJID": jid_or_empty(meta.creator.as_ref()),
        "OwnerPN": jid_or_empty(meta.creator_pn.as_ref()),
        "Name": meta.subject.clone().unwrap_or_default(),
        "NameSetAt": go_time(meta.subject_time),
        "NameSetBy": jid_or_empty(meta.subject_owner.as_ref()),
        "NameSetByPN": jid_or_empty(meta.subject_owner_pn.as_ref()),
        "Topic": meta.description.clone().unwrap_or_default(),
        "TopicID": meta.description_id.clone().unwrap_or_default(),
        "TopicSetAt": go_time(meta.description_time),
        "TopicSetBy": jid_or_empty(meta.description_owner.as_ref()),
        "TopicSetByPN": jid_or_empty(meta.description_owner_pn.as_ref()),
        "TopicDeleted": false,
        "IsLocked": meta.is_locked,
        "IsAnnounce": meta.is_announcement,
        "AnnounceVersionID": "",
        "IsEphemeral": meta.ephemeral.is_some(),
        "DisappearingTimer": expiration,
        "IsIncognito": false,
        "IsParent": meta.is_parent_group,
        "DefaultMembershipApprovalMode": "",
        "LinkedParentJID": jid_or_empty(meta.parent_group_jid.as_ref()),
        "IsDefaultSubGroup": meta.is_default_sub_group,
        "IsJoinApprovalRequired": meta.membership_approval,
        "AddressingMode": meta.addressing_mode.as_str(),
        "GroupCreated": go_time(meta.creation_time),
        "CreatorCountryCode": meta.creator_country_code.clone().unwrap_or_default(),
        "ParticipantVersionID": meta.participant_version_id.clone().unwrap_or_default(),
        "Participants": meta.participants.iter().map(participant_raw).collect::<Vec<_>>(),
        "MemberAddMode": meta.member_add_mode.map(|m| m.as_str()).unwrap_or_default(),
        "MemberShareHistoryMode": meta
            .member_share_history_mode
            .map(|m| m.as_str())
            .unwrap_or_default(),
        "Suspended": meta.is_suspended,
    })
}

/// A group with only what an overview knows (too large to fetch whole).
pub fn group_info_overview(id: &Jid, subject: Option<&str>) -> Value {
    json!({
        "JID": id.to_string(),
        "Name": subject.unwrap_or_default(),
        "Participants": [],
    })
}

/// GOWS `ToGroupParticipants`: `{id, pn, role}`.
pub fn participants_v2(meta: &GroupMetadata) -> Vec<Value> {
    meta.participants
        .iter()
        .map(|p| {
            let role = if p.is_super_admin() {
                "superadmin"
            } else if p.is_admin() {
                "admin"
            } else {
                "participant"
            };
            json!({
                "id": ids::to_cus(&p.jid.to_string()),
                "pn": p.phone_number.as_ref().map(|j| ids::to_cus(&j.to_string())),
                "role": role,
            })
        })
        .collect()
}

/// `GroupInfo` (GOWS `ToGroupInfo`).
pub fn group_info_v2(meta: &GroupMetadata) -> Value {
    json!({
        "id": meta.id.to_string(),
        "subject": meta.subject.clone().unwrap_or_default(),
        "description": meta.description.clone().unwrap_or_default(),
        "participants": participants_v2(meta),
        "membersCanAddNewMember": meta.member_add_mode.map(|m| m.as_str()) == Some("all_member_add"),
        // GOWS writes `!!IsAnnounce` here, inverted against its own partial
        // update; ruwa sends what the field means.
        "membersCanSendMessages": !meta.is_announcement,
        "newMembersApprovalRequired": meta.membership_approval,
    })
}

/// `GroupParticipantTag` for every participant with a label.
pub fn participant_tags(meta: &GroupMetadata) -> Vec<Value> {
    meta.participants
        .iter()
        .filter_map(|p| {
            let details = p.details.as_ref()?;
            let tag = details.participant_label.as_deref()?;
            Some(json!({
                "id": ids::to_cus(&p.jid.to_string()),
                "tag": tag,
                "timestamp": details.participant_label_mtime,
            }))
        })
        .collect()
}

/// Member tags seen by a session. Tags travel as group protocol messages,
/// so the server's group metadata may not carry them (GOWS keeps its own
/// store too). Keyed by group, then participant (`@c.us`/`@lid`).
#[derive(Debug, Default)]
pub struct Tags {
    inner: std::sync::Mutex<std::collections::HashMap<String, GroupTags>>,
}

/// Participant → (tag, timestamp); `None` tag = removed.
type GroupTags = std::collections::BTreeMap<String, (Option<String>, i64)>;

impl Tags {
    pub fn record(&self, group: &str, participant: &str, tag: Option<String>, timestamp: i64) {
        self.inner
            .lock()
            .expect("tags")
            .entry(ids::to_cus(group))
            .or_default()
            .insert(ids::to_cus(participant), (tag, timestamp));
    }

    fn of(&self, group: &str) -> GroupTags {
        self.inner
            .lock()
            .expect("tags")
            .get(&ids::to_cus(group))
            .cloned()
            .unwrap_or_default()
    }

    /// Metadata tags, overridden by the ones seen in messages.
    pub fn merged(&self, meta: &GroupMetadata) -> Vec<Value> {
        let mut out: std::collections::BTreeMap<String, Value> = participant_tags(meta)
            .into_iter()
            .filter_map(|t| Some((t["id"].as_str()?.to_owned(), t)))
            .collect();
        for (id, (tag, ts)) in self.of(&meta.id.to_string()) {
            match tag {
                Some(tag) => {
                    out.insert(id.clone(), json!({"id": id, "tag": tag, "timestamp": ts}));
                }
                None => {
                    out.remove(&id);
                }
            }
        }
        out.into_values().collect()
    }

    /// One participant's tag, checking every address the group knows.
    pub fn one(&self, meta: &GroupMetadata, participant: &str) -> Value {
        let wanted = ids::to_cus(participant);
        let mut aliases = vec![wanted.clone()];
        if let Some(p) = meta.participants.iter().find(|p| {
            [Some(&p.jid), p.phone_number.as_ref(), p.lid.as_ref()]
                .into_iter()
                .flatten()
                .any(|j| ids::to_cus(&j.to_string()) == wanted)
        }) {
            aliases.extend(
                [Some(&p.jid), p.phone_number.as_ref(), p.lid.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|j| ids::to_cus(&j.to_string())),
            );
        }
        let seen = self.of(&meta.id.to_string());
        if let Some((id, (tag, ts))) = aliases
            .iter()
            .find_map(|a| seen.get(a).map(|v| (a.clone(), v.clone())))
        {
            return match tag {
                Some(tag) => json!({"id": id, "tag": tag, "timestamp": ts}),
                None => json!({"id": wanted, "tag": null, "timestamp": null}),
            };
        }
        participant_tag(meta, participant)
    }
}

/// One participant's tag (GOWS answers `tag: null` when it has none).
pub fn participant_tag(meta: &GroupMetadata, participant: &str) -> Value {
    let wanted = ids::to_cus(participant);
    let found = meta.participants.iter().find(|p| {
        ids::to_cus(&p.jid.to_string()) == wanted
            || p.phone_number
                .as_ref()
                .is_some_and(|j| ids::to_cus(&j.to_string()) == wanted)
            || p.lid
                .as_ref()
                .is_some_and(|j| ids::to_cus(&j.to_string()) == wanted)
    });
    let details = found.and_then(|p| p.details.as_ref());
    match details.and_then(|d| d.participant_label.as_deref()) {
        Some(tag) => json!({
            "id": ids::to_cus(&found.unwrap().jid.to_string()),
            "tag": tag,
            "timestamp": details.and_then(|d| d.participant_label_mtime),
        }),
        None => json!({"id": wanted, "tag": null, "timestamp": null}),
    }
}

/// whatsmeow's `UpdateGroupParticipants` answer: `[]GroupParticipant` with
/// the error code per participant.
pub fn change_result(r: &ParticipantChangeResponse) -> Value {
    let error = r
        .error
        .as_deref()
        .and_then(|e| e.parse::<i64>().ok())
        .unwrap_or(if r.error.is_some() { 500 } else { 0 });
    json!({
        "JID": r.jid.to_string(),
        "PhoneNumber": jid_or_empty(r.phone_number.as_ref()),
        "LID": if r.jid.is_lid() { r.jid.to_string() } else { String::new() },
        "IsAdmin": false,
        "IsSuperAdmin": false,
        "DisplayName": "",
        "Error": error,
        "AddRequest": r.add_request.as_ref().map(|a| json!({
            "Code": a.code,
            "Expiration": format_go_time(a.expiration as i64),
        })),
    })
}

/// `GroupJoinRequest` (GOWS `ToGroupJoinRequest`).
pub fn join_request(r: &MembershipRequest) -> Value {
    json!({
        "requesterId": ids::to_cus(&r.jid.to_string()),
        "addedById": null,
        "parentGroupId": null,
        "requestMethod": null,
        "timestamp": r.request_time.unwrap_or(0),
    })
}

/// `GroupJoinRequestResult` (GOWS `ToGroupJoinRequestResult`).
pub fn join_request_result(r: &ParticipantChangeResponse) -> Value {
    let mut out = json!({
        "requesterId": ids::to_cus(&r.jid.to_string()),
        "success": r.is_ok(),
    });
    if let Some(e) = r.error.as_deref() {
        out["error"] = e
            .parse::<i64>()
            .map_or_else(|_| Value::from(e), Value::from);
    }
    out
}

fn participant_list(list: &[GroupParticipantInfo], role: &str) -> Vec<Value> {
    list.iter()
        .map(|p| {
            let id = ids::to_cus(&p.jid.to_string());
            let pn = p
                .phone_number
                .as_ref()
                .map(|j| ids::to_cus(&j.to_string()))
                .or_else(|| (!p.jid.is_lid()).then(|| id.clone()));
            json!({"id": id, "pn": pn, "role": role})
        })
        .collect()
}

/// What a group notification turns into.
#[derive(Debug, Default)]
pub struct Derived {
    /// `(event, payload)` ready to send (`timestamp` is the caller's now).
    pub events: Vec<(&'static str, Value)>,
    /// We were added or created the group: `group.v2.join` needs the full
    /// group info, fetched by the caller.
    pub joined: bool,
}

/// GOWS `ToGroupV2*Event(s)` over one whatsapp-rust group notification.
/// `is_me` tells our own JIDs (PN or LID).
pub fn derived(update: &GroupUpdate, now_ms: i64, is_me: impl Fn(&Jid) -> bool) -> Derived {
    let group = json!({"id": update.group_jid.to_string()});
    let data = serde_json::to_value(update).unwrap_or(Value::Null);
    let mut out = Derived::default();
    let mut participants = |kind: &'static str, role: &str, list: &[GroupParticipantInfo]| {
        if !list.is_empty() {
            out.events.push((
                "group.v2.participants",
                json!({
                    "group": group,
                    "type": kind,
                    "timestamp": now_ms,
                    "participants": participant_list(list, role),
                    "_data": data,
                }),
            ));
        }
    };
    let mine = |list: &[GroupParticipantInfo]| {
        list.iter().any(|p| {
            is_me(&p.jid)
                || p.phone_number.as_ref().is_some_and(&is_me)
                || p.lid.as_ref().is_some_and(&is_me)
        })
    };
    let mut update_fields: Option<Value> = None;
    let mut left = false;
    match &*update.action {
        A::Add {
            participants: list, ..
        } => {
            participants("join", "participant", list);
            out.joined = mine(list);
        }
        A::Remove {
            participants: list, ..
        } => {
            participants("leave", "left", list);
            left = mine(list);
        }
        A::Promote {
            participants: list, ..
        } => participants("promote", "admin", list),
        A::Demote {
            participants: list, ..
        } => participants("demote", "participant", list),
        A::Create { .. } => out.joined = true,
        A::Subject { subject, .. } => update_fields = Some(json!({"subject": subject})),
        A::Description { description, .. } => {
            update_fields = Some(json!({"description": description.clone().unwrap_or_default()}))
        }
        A::Announce => update_fields = Some(json!({"membersCanSendMessages": false})),
        A::NotAnnounce => update_fields = Some(json!({"membersCanSendMessages": true})),
        A::MembershipApprovalMode { enabled, .. } => {
            update_fields = Some(json!({"newMembersApprovalRequired": enabled}))
        }
        A::Invite { code, .. } => {
            update_fields = Some(json!({"invite": format!("https://chat.whatsapp.com/{code}")}))
        }
        A::CreatedMembershipRequests {
            request_method,
            requests,
            ..
        } => {
            // A request made through an invite link arrives as an empty
            // `<created_membership_requests>`: the requester is the
            // notification's author (`participant` / `participant_pn`).
            let author = || {
                update.participant.as_ref().map(|jid| {
                    (
                        jid.to_string(),
                        update.participant_pn.as_ref().map(|j| j.to_string()),
                    )
                })
            };
            let requesters: Vec<(String, Option<String>)> = if requests.is_empty() {
                author().into_iter().collect()
            } else {
                requests
                    .iter()
                    .map(|r| {
                        (
                            r.jid.to_string(),
                            r.phone_number.as_ref().map(|j| j.to_string()),
                        )
                    })
                    .collect()
            };
            for (jid, pn) in requesters {
                out.events.push((
                    "group.v2.participants.join-request",
                    json!({
                        "group": group,
                        "action": "created",
                        "requesterId": ids::to_cus(&jid),
                        "requesterPn": pn.as_deref().map(ids::to_cus),
                        "requestMethod": request_method.as_str(),
                        "timestamp": now_ms,
                        "_data": data,
                    }),
                ));
            }
        }
        A::RevokedMembershipRequests {
            participants: list, ..
        } => {
            // One wire change for both: the requester cancelling (revoked)
            // or an admin rejecting (rejected), told apart by the author.
            for jid in list {
                let by_self = update.participant.as_ref() == Some(jid)
                    || update.participant_pn.as_ref() == Some(jid);
                out.events.push((
                    "group.v2.participants.join-request",
                    json!({
                        "group": group,
                        "action": if by_self { "revoked" } else { "rejected" },
                        "requesterId": ids::to_cus(&jid.to_string()),
                        // The SDK drops the request's `phone_number`; when the
                        // requester cancelled, it is the author's PN.
                        "requesterPn": if by_self {
                            update.participant_pn.as_ref().map(|j| ids::to_cus(&j.to_string()))
                        } else {
                            None
                        },
                        "requestMethod": null,
                        "timestamp": now_ms,
                        "_data": data,
                    }),
                ));
            }
        }
        _ => {}
    }
    if left {
        out.events.push((
            "group.v2.leave",
            json!({"timestamp": now_ms, "group": group, "_data": data}),
        ));
    }
    if let Some(mut fields) = update_fields {
        fields["id"] = update.group_jid.to_string().into();
        out.events.push((
            "group.v2.update",
            json!({"timestamp": now_ms, "group": fields, "_data": data}),
        ));
    }
    out
}

/// `GroupV2JoinEvent`.
pub fn join_payload(meta: &GroupMetadata, now_ms: i64, data: Value) -> Value {
    json!({"timestamp": now_ms, "group": group_info_v2(meta), "_data": data})
}
