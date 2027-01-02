//! Group metadata mutations (photo, name, locked, announce, topic, member
//! add mode, join approval).

use std::collections::BTreeMap;

use std::sync::LazyLock;

use regex::Regex;

use super::{
    AnnounceRequest, JoinApprovalRequest, LockedRequest, MAX_NAME_CHARS, MemberAddModeRequest,
    NameRequest, TopicRequest, blank, group_jid, group_required,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    media::{self, Upload},
    usecase::{
        chat::{ozzo, required},
        send::must_login,
    },
    wa::sdk::{
        GroupDescription, GroupSubject, MemberAddMode, MembershipApprovalMode, PreviousDescription,
    },
};

/// `None` removes the photo. Returns the new picture id (empty on removal).
pub async fn set_photo(
    device: &DeviceInstance,
    group_id: &str,
    photo: Option<Upload>,
) -> ApiResult<String> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id).await?;
    let groups = client.groups();
    match photo {
        Some(upload) => {
            let jpeg = media::image::group_photo(&upload.bytes).map_err(ApiError::internal)?;
            groups
                .set_profile_picture(group, jpeg.into())
                .await
                .map(|r| r.id)
                .map_err(ApiError::internal)
        }
        None => groups
            .remove_profile_picture(group)
            .await
            .map(|_| String::new())
            .map_err(ApiError::internal),
    }
}

pub async fn set_name(device: &DeviceInstance, req: NameRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "group_id", &req.group_id);
    if blank(&req.name) {
        errors.insert("name", "cannot be blank".into());
    } else if req.name.chars().count() > MAX_NAME_CHARS {
        errors.insert("name", "the length must be between 1 and 25".into());
    }
    ozzo(errors)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    let subject = GroupSubject::new(req.name).map_err(ApiError::internal)?;
    client
        .groups()
        .set_subject(group, subject)
        .await
        .map_err(ApiError::internal)
}

pub async fn set_locked(device: &DeviceInstance, req: LockedRequest) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    client
        .groups()
        .set_locked(group, req.locked)
        .await
        .map_err(ApiError::internal)
}

pub async fn set_announce(device: &DeviceInstance, req: AnnounceRequest) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    client
        .groups()
        .set_announce(group, req.announce)
        .await
        .map_err(ApiError::internal)
}

/// An empty topic removes the description.
pub async fn set_topic(device: &DeviceInstance, req: TopicRequest) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    let description = if req.topic.is_empty() {
        None
    } else {
        Some(GroupDescription::new(req.topic).map_err(ApiError::internal)?)
    };
    client
        .groups()
        .set_description(group, description, PreviousDescription::Resolve)
        .await
        .map_err(ApiError::internal)
}

/// GOWA `groupJID` (validations/group_validation.go).
static GROUP_JID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+(-[0-9]+)?@g\.us$").expect("valid regex"));

/// ozzo `Required` then `Match(groupJID)`.
fn group_id_rule(errors: &mut BTreeMap<&'static str, String>, group_id: &str) {
    if group_id.is_empty() {
        errors.insert("group_id", "cannot be blank".to_owned());
    } else if !GROUP_JID.is_match(group_id) {
        errors.insert("group_id", "must be in a valid format".to_owned());
    }
}

/// GOWA v10.6.0 `SetGroupMemberAddMode`: `admin_add` or `all_member_add`.
pub async fn set_member_add_mode(
    device: &DeviceInstance,
    req: MemberAddModeRequest,
) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    group_id_rule(&mut errors, &req.group_id);
    let mode = match req.member_add_mode.as_str() {
        "" => {
            errors.insert("member_add_mode", "cannot be blank".to_owned());
            None
        }
        "admin_add" => Some(MemberAddMode::AdminAdd),
        "all_member_add" => Some(MemberAddMode::AllMemberAdd),
        _ => {
            errors.insert("member_add_mode", "must be a valid value".to_owned());
            None
        }
    };
    ozzo(errors)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    client
        .groups()
        .set_member_add_mode(group, mode.unwrap_or_default())
        .await
        .map_err(ApiError::internal)
}

/// GOWA v10.6.0 `SetGroupJoinApproval`.
pub async fn set_join_approval(device: &DeviceInstance, req: JoinApprovalRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    group_id_rule(&mut errors, &req.group_id);
    if req.join_approval.is_none() {
        errors.insert("join_approval", "is required".to_owned());
    }
    ozzo(errors)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    let mode = if req.join_approval == Some(true) {
        MembershipApprovalMode::On
    } else {
        MembershipApprovalMode::Off
    };
    client
        .groups()
        .set_membership_approval(group, mode)
        .await
        .map_err(ApiError::internal)
}
