//! `/group/*` logic (GOWA `usecase/group.go`, `validations/group_validation.go`).

mod info;
mod participants;
mod settings;

pub use info::{MyGroupsRequest, info, my_groups};
pub use participants::{join_requests, manage_join_requests, manage_participants, participants};
pub use settings::{
    set_announce, set_join_approval, set_locked, set_member_add_mode, set_name, set_photo,
    set_topic,
};

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::{
        chat::{format_go_time, ozzo, required},
        names,
        send::{must_login, resolve_recipient},
    },
    wa::{
        Jid, jid,
        sdk::{GroupCreateOptions, GroupParticipantOptions, JoinGroupResult, prelude::Client},
    },
};

pub(super) const MAX_NAME_CHARS: usize = 25;
/// Groups per batch metadata IQ (well under the SDK's 10,000 cap).
pub const BATCH_LIMIT: usize = 200;

/// Fiber binds `locked=true` from JSON and `locked=1|t|true` from forms.
fn lenient_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    struct V;
    impl serde::de::Visitor<'_> for V {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a boolean")
        }
        fn visit_bool<E>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<bool, E> {
            match v {
                "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
                "0" | "f" | "F" | "FALSE" | "false" | "False" | "" => Ok(false),
                _ => Err(E::custom(format!("invalid boolean {v:?}"))),
            }
        }
    }
    d.deserialize_any(V)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct JoinRequest {
    pub link: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LeaveRequest {
    pub group_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreateRequest {
    pub title: String,
    pub participants: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ParticipantRequest {
    pub group_id: String,
    pub participants: Vec<String>,
    /// Add only (`POST /group/participants`): send private invite on 403 add_request.
    #[serde(deserialize_with = "lenient_bool")]
    pub send_invite: bool,
    /// Add only (requires `send_invite`): custom private invite message text.
    pub invite_caption: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct NameRequest {
    pub group_id: String,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LockedRequest {
    pub group_id: String,
    #[serde(deserialize_with = "lenient_bool")]
    pub locked: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AnnounceRequest {
    pub group_id: String,
    #[serde(deserialize_with = "lenient_bool")]
    pub announce: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MemberAddModeRequest {
    pub group_id: String,
    pub member_add_mode: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct JoinApprovalRequest {
    pub group_id: String,
    /// `None` when omitted or `null` (GOWA `*bool` with `NotNil`).
    #[serde(deserialize_with = "lenient_opt_bool")]
    pub join_approval: Option<bool>,
}

fn lenient_opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    struct Wrap(#[serde(deserialize_with = "lenient_bool")] bool);
    Ok(Option::<Wrap>::deserialize(d)?.map(|Wrap(v)| v))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TopicRequest {
    pub group_id: String,
    pub topic: String,
}

/// `whatsmeow.ParticipantChange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Add,
    Remove,
    Promote,
    Demote,
}

/// `whatsmeow.ParticipantRequestChange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestAction {
    Approve,
    Reject,
}

impl RequestAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ParticipantAddRequest {
    pub invite_sent: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub invite_message_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub invite_error: String,
}

#[derive(Debug, Serialize)]
pub struct ParticipantStatus {
    pub participant: String,
    pub status: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_request: Option<ParticipantAddRequest>,
}

#[derive(Debug, Serialize)]
pub struct GroupParticipant {
    pub jid: String,
    pub phone_number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    pub is_admin: bool,
    pub is_super_admin: bool,
}

#[derive(Debug, Serialize)]
pub struct ParticipantsResponse {
    pub group_id: String,
    pub name: String,
    pub participants: Vec<GroupParticipant>,
}

#[derive(Debug, Serialize)]
pub struct JoinRequestItem {
    pub jid: String,
    pub phone_number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    pub requested_at: String,
}

#[derive(Debug, Serialize)]
pub struct InfoFromLink {
    pub group_id: String,
    pub name: String,
    pub topic: String,
    pub created_at: String,
    pub participant_count: usize,
    pub is_locked: bool,
    pub is_announce: bool,
    pub is_ephemeral: bool,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct InviteLink {
    pub invite_link: String,
    pub group_id: String,
}

#[derive(Debug, Serialize)]
pub struct PhotoResponse {
    pub picture_id: String,
    pub message: String,
}

pub(super) fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// `validation.Required` + `validation.Each(validation.Required)` on a slice.
fn participants_rule(errors: &mut BTreeMap<&'static str, String>, list: &[String]) {
    if list.is_empty() {
        errors.insert("participants", "cannot be blank".into());
        return;
    }
    let bad: Vec<String> = list
        .iter()
        .enumerate()
        .filter(|(_, p)| blank(p))
        .map(|(i, _)| format!("{i}: cannot be blank"))
        .collect();
    if !bad.is_empty() {
        errors.insert("participants", format!("({}.)", bad.join("; ")));
    }
}

pub(super) fn group_required(group_id: &str) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "group_id", group_id);
    ozzo(errors)
}

pub(super) fn group_and_participants(group_id: &str, list: &[String]) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "group_id", group_id);
    participants_rule(&mut errors, list);
    ozzo(errors)
}

/// GOWA `participantToJID`: always `@s.whatsapp.net`, always checked against
/// WhatsApp, unlike other non-send paths since GOWA v10.6.0; duplicates dropped.
pub(super) async fn participants_to_jids(client: &Client, raw: &[String]) -> ApiResult<Vec<Jid>> {
    let mut out: Vec<Jid> = Vec::new();
    for participant in raw {
        let not_registered = || ApiError::invalid_jid("user is not registered");
        let parsed = jid::parse_jid(&format!("{participant}@s.whatsapp.net"))
            .map_err(|_| not_registered())?;
        let found = if jid::is_pn_user(&parsed) {
            let bare = Jid::pn(parsed.user.trim_start_matches('+'));
            if bare.user.is_empty() {
                return Err(not_registered());
            }
            let results = client
                .contacts()
                .is_on_whatsapp(std::slice::from_ref(&bare))
                .await
                .map_err(|e| {
                    ApiError::internal(format!("failed to check {} on WhatsApp: {e}", bare.user))
                })?;
            results
                .into_iter()
                .find(|r| r.is_registered)
                .map(|r| r.jid.to_non_ad())
                .ok_or_else(not_registered)?
        } else {
            parsed
        };
        if !out.contains(&found) {
            out.push(found);
        }
    }
    Ok(out)
}

/// `ValidateJidWithLogin` for a group id (login is checked by the caller).
pub(super) async fn group_jid(client: &Client, raw: &str) -> ApiResult<Jid> {
    resolve_recipient(client, raw).await
}

/// GOWA `ResolveLIDToPhone`: the phone JID for a LID when known.
pub(super) async fn phone_jid(client: &Client, wire: &Jid, alt: Option<&Jid>) -> Option<Jid> {
    if jid::is_pn_user(wire) {
        return Some(wire.to_non_ad());
    }
    if wire.is_lid()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&wire.to_non_ad()).await
    {
        return Some(Jid::pn(&*entry.phone_number));
    }
    alt.filter(|j| jid::is_pn_user(j)).map(Jid::to_non_ad)
}

/// Contact-book names for the given JIDs, keyed by JID string.
pub(super) async fn contact_names(
    device: &DeviceInstance,
    jids: Vec<String>,
) -> HashMap<String, String> {
    let Ok(contacts) = device
        .chats()
        .contacts(&device.storage_partition(), jids)
        .await
    else {
        return HashMap::new();
    };
    contacts
        .into_iter()
        .filter_map(|(jid, c)| {
            let name = names::preferred_contact_name(Some(&c), "");
            (!name.is_empty()).then_some((jid, name))
        })
        .collect()
}

pub async fn join_with_link(device: &DeviceInstance, req: JoinRequest) -> ApiResult<String> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "link", &req.link);
    ozzo(errors)?;
    let client = must_login(device)?;
    let result = client
        .groups()
        .join_with_invite_code(&req.link)
        .await
        .map_err(ApiError::internal)?;
    Ok(match result {
        JoinGroupResult::Joined(j) | JoinGroupResult::PendingApproval(j) => j.to_string(),
        #[allow(unreachable_patterns)]
        other => other.group_jid().to_string(),
    })
}

pub async fn leave(device: &DeviceInstance, req: LeaveRequest) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    client
        .groups()
        .leave(group)
        .await
        .map_err(ApiError::internal)
}

pub async fn create(device: &DeviceInstance, req: CreateRequest) -> ApiResult<String> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "title", &req.title);
    participants_rule(&mut errors, &req.participants);
    ozzo(errors)?;
    let client = must_login(device)?;
    let participants = participants_to_jids(&client, &req.participants).await?;
    let options = GroupCreateOptions::builder()
        .subject(req.title)
        .participants(
            participants
                .into_iter()
                .map(GroupParticipantOptions::new)
                .collect(),
        )
        .finish();
    let created = client
        .groups()
        .create_group(options)
        .await
        .map_err(ApiError::internal)?;
    Ok(created.metadata.id.to_string())
}

pub async fn info_from_link(device: &DeviceInstance, link: &str) -> ApiResult<InfoFromLink> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "link", link);
    ozzo(errors)?;
    let client = must_login(device)?;
    let meta = client
        .groups()
        .get_invite_info(link)
        .await
        .map_err(ApiError::internal)?;
    let topic = meta.description.clone().unwrap_or_default();
    Ok(InfoFromLink {
        group_id: meta.id.to_string(),
        name: meta.subject.clone().unwrap_or_default(),
        topic: topic.clone(),
        created_at: format_go_time(meta.creation_time.unwrap_or(0) as i64),
        participant_count: if meta.participants.is_empty() {
            meta.participant_count.unwrap_or(0) as usize
        } else {
            meta.participants.len()
        },
        is_locked: meta.is_locked,
        is_announce: meta.is_announcement,
        is_ephemeral: meta
            .ephemeral
            .as_ref()
            .is_some_and(|e| e.expiration.unwrap_or(0) > 0),
        description: topic,
    })
}

pub async fn invite_link(
    device: &DeviceInstance,
    group_id: &str,
    reset: bool,
) -> ApiResult<InviteLink> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id).await?;
    let link = client
        .groups()
        .get_invite_link(group, reset)
        .await
        .map_err(ApiError::internal)?;
    Ok(InviteLink {
        invite_link: link,
        group_id: group_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(r: ApiResult<()>) -> String {
        r.unwrap_err().message
    }

    #[test]
    fn participant_validation_matches_ozzo() {
        assert_eq!(
            err(group_and_participants("", &[])),
            "group_id: cannot be blank; participants: cannot be blank."
        );
        assert_eq!(
            err(group_and_participants(
                "1@g.us",
                &["62".into(), "".into(), " ".into()]
            )),
            "participants: (1: cannot be blank; 2: cannot be blank.)."
        );
        assert!(group_and_participants("1@g.us", &["62".into()]).is_ok());
    }

    #[test]
    fn lenient_bool_reads_json_and_forms() {
        let json: LockedRequest =
            serde_json::from_str(r#"{"group_id":"1","locked":true}"#).unwrap();
        assert!(json.locked);
        let form: LockedRequest = serde_html_form::from_str("group_id=1&locked=1").unwrap();
        assert!(form.locked);
        let form: AnnounceRequest = serde_html_form::from_str("group_id=1&announce=false").unwrap();
        assert!(!form.announce);
        let missing: AnnounceRequest = serde_json::from_str(r#"{"group_id":"1"}"#).unwrap();
        assert!(!missing.announce);
        for (body, want) in [
            (r#"{"join_approval":true}"#, Some(true)),
            (r#"{"join_approval":false}"#, Some(false)),
            (r#"{"join_approval":null}"#, None),
            ("{}", None),
        ] {
            let req: JoinApprovalRequest = serde_json::from_str(body).unwrap();
            assert_eq!(req.join_approval, want, "{body}");
        }
        let form: JoinApprovalRequest =
            serde_html_form::from_str("group_id=1&join_approval=1").unwrap();
        assert_eq!(form.join_approval, Some(true));
    }
}
