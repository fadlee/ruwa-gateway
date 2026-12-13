//! Group metadata mutations (photo, name, locked, announce, topic).

use std::collections::BTreeMap;

use super::{
    AnnounceRequest, LockedRequest, MAX_NAME_CHARS, NameRequest, TopicRequest, blank, group_jid,
    group_required,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    media::{self, Upload},
    usecase::{
        chat::{ozzo, required},
        send::must_login,
    },
    wa::sdk::{GroupDescription, GroupSubject, PreviousDescription},
};

/// `None` removes the photo. Returns the new picture id (empty on removal).
pub async fn set_photo(
    device: &DeviceInstance,
    group_id: &str,
    photo: Option<Upload>,
    account_validation: bool,
) -> ApiResult<String> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id, account_validation).await?;
    let groups = client.groups();
    match photo {
        Some(upload) => {
            let jpeg = media::image::group_photo(&upload.bytes).map_err(ApiError::internal)?;
            groups
                .set_profile_picture(group, jpeg)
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

pub async fn set_name(
    device: &DeviceInstance,
    req: NameRequest,
    account_validation: bool,
) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    required(&mut errors, "group_id", &req.group_id);
    if blank(&req.name) {
        errors.insert("name", "cannot be blank".into());
    } else if req.name.chars().count() > MAX_NAME_CHARS {
        errors.insert("name", "the length must be between 1 and 25".into());
    }
    ozzo(errors)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id, account_validation).await?;
    let subject = GroupSubject::new(req.name).map_err(ApiError::internal)?;
    client
        .groups()
        .set_subject(group, subject)
        .await
        .map_err(ApiError::internal)
}

pub async fn set_locked(
    device: &DeviceInstance,
    req: LockedRequest,
    account_validation: bool,
) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id, account_validation).await?;
    client
        .groups()
        .set_locked(group, req.locked)
        .await
        .map_err(ApiError::internal)
}

pub async fn set_announce(
    device: &DeviceInstance,
    req: AnnounceRequest,
    account_validation: bool,
) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id, account_validation).await?;
    client
        .groups()
        .set_announce(group, req.announce)
        .await
        .map_err(ApiError::internal)
}

/// An empty topic removes the description.
pub async fn set_topic(
    device: &DeviceInstance,
    req: TopicRequest,
    account_validation: bool,
) -> ApiResult<()> {
    group_required(&req.group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id, account_validation).await?;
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
