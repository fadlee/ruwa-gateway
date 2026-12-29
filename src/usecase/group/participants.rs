//! Group participant and join-request management.

use std::collections::HashMap;

use super::{
    Action, GroupParticipant, JoinRequestItem, ParticipantAddRequest, ParticipantRequest,
    ParticipantStatus, ParticipantsResponse, RequestAction, contact_names, group_and_participants,
    group_jid, group_required, participants_to_jids, phone_jid,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::{
        chat::format_go_time,
        send::{deliver, must_login},
    },
    wa::{Jid, proto, sdk},
};

const DEFAULT_INVITE_CAPTION: &str = "You have been invited to join this WhatsApp group.";

pub async fn manage_participants(
    device: &DeviceInstance,
    req: ParticipantRequest,
    action: Action,
) -> ApiResult<Vec<ParticipantStatus>> {
    group_and_participants(&req.group_id, &req.participants)?;
    let caption_set = !req.invite_caption.trim().is_empty();
    if action != Action::Add && (req.send_invite || caption_set) {
        return Err(ApiError::validation(
            "send_invite and invite_caption are only supported when adding participants",
        ));
    }
    if caption_set && !req.send_invite {
        return Err(ApiError::validation(
            "invite_caption requires send_invite=true",
        ));
    }
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    let participants = participants_to_jids(&client, &req.participants).await?;
    let groups = client.groups();
    let changed = match action {
        Action::Add => groups.add_participants(group.clone(), &participants).await,
        Action::Remove => {
            groups
                .remove_participants(group.clone(), &participants)
                .await
        }
        Action::Promote => {
            groups
                .promote_participants(group.clone(), &participants)
                .await
        }
        Action::Demote => {
            groups
                .demote_participants(group.clone(), &participants)
                .await
        }
    }
    .map_err(ApiError::internal)?;

    let needs_invite = action == Action::Add
        && req.send_invite
        && changed
            .iter()
            .any(|p| p.error.as_deref() == Some("403") && p.add_request.is_some());
    let group_name = if needs_invite {
        client
            .groups()
            .fetch_metadata(&group)
            .await
            .ok()
            .and_then(|m| m.subject)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let invite_caption = if caption_set {
        req.invite_caption.trim()
    } else {
        DEFAULT_INVITE_CAPTION
    };

    let mut out = Vec::with_capacity(changed.len());
    for p in changed {
        let (status, message) = match (&p.error, &p.add_request) {
            // GOWA: a 403 that carries an invite token means "could not add".
            (Some(code), Some(_)) if code == "403" => {
                ("error", "Failed to add participant".to_owned())
            }
            // GOWA reports every other outcome as success; a server error
            // code is surfaced instead of hidden.
            (Some(code), _) => ("error", format!("Action failed (code {code})")),
            (None, _) => ("success", "Action success".to_owned()),
        };
        let add_request = if action == Action::Add
            && req.send_invite
            && p.error.as_deref() == Some("403")
            && let Some(ar) = &p.add_request
        {
            let mut invite = proto::message::GroupInviteMessage::default();
            invite.group_jid = Some(group.to_string());
            invite.invite_code = Some(ar.code.clone());
            invite.invite_expiration = Some(ar.expiration as i64);
            if !group_name.is_empty() {
                invite.group_name = Some(group_name.clone());
            }
            invite.caption = Some(invite_caption.to_owned());
            let mut msg = proto::Message::default();
            msg.group_invite_message = sdk::protobuf::MessageField::some(invite);
            match deliver(device, &client, &p.jid, msg, invite_caption).await {
                Ok(id) => Some(ParticipantAddRequest {
                    invite_sent: true,
                    invite_message_id: id,
                    invite_error: String::new(),
                }),
                Err(err) => Some(ParticipantAddRequest {
                    invite_sent: false,
                    invite_message_id: String::new(),
                    invite_error: err.message,
                }),
            }
        } else {
            None
        };
        out.push(ParticipantStatus {
            participant: p.jid.to_string(),
            status: status.into(),
            message,
            add_request,
        });
    }
    Ok(out)
}

pub(super) fn participant_view(
    p: &crate::wa::sdk::GroupParticipant,
    phone: Option<&Jid>,
    names: &HashMap<String, String>,
) -> GroupParticipant {
    let lid = match (&p.lid, p.jid.is_lid()) {
        (Some(l), _) => l.to_non_ad().to_string(),
        (None, true) => p.jid.to_non_ad().to_string(),
        _ => String::new(),
    };
    let display_name = phone
        .and_then(|j| names.get(&j.to_string()))
        .or_else(|| names.get(&p.jid.to_non_ad().to_string()))
        .cloned()
        .unwrap_or_default();
    GroupParticipant {
        jid: p.jid.to_string(),
        phone_number: phone.map(|j| j.user.to_string()).unwrap_or_default(),
        lid,
        display_name,
        is_admin: p.is_admin(),
        is_super_admin: p.is_super_admin(),
    }
}

pub async fn participants(
    device: &DeviceInstance,
    group_id: &str,
) -> ApiResult<ParticipantsResponse> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id).await?;
    let meta = client
        .groups()
        .fetch_metadata(&group)
        .await
        .map_err(ApiError::internal)?;

    let mut phones = Vec::with_capacity(meta.participants.len());
    for p in &meta.participants {
        phones.push(phone_jid(&client, &p.jid, p.phone_number.as_ref()).await);
    }
    let lookups = meta
        .participants
        .iter()
        .zip(&phones)
        .flat_map(|(p, phone)| {
            [
                phone.as_ref().map(|j| j.to_string()),
                Some(p.jid.to_non_ad().to_string()),
            ]
        })
        .flatten()
        .collect();
    let names = contact_names(device, lookups).await;

    Ok(ParticipantsResponse {
        group_id: group.to_string(),
        name: meta.subject.clone().unwrap_or_default(),
        participants: meta
            .participants
            .iter()
            .zip(&phones)
            .map(|(p, phone)| participant_view(p, phone.as_ref(), &names))
            .collect(),
    })
}

pub async fn join_requests(
    device: &DeviceInstance,
    group_id: &str,
) -> ApiResult<Vec<JoinRequestItem>> {
    group_required(group_id)?;
    let client = must_login(device)?;
    let group = group_jid(&client, group_id).await?;
    let requests = client
        .groups()
        .get_membership_requests(group)
        .await
        .map_err(ApiError::internal)?;

    let mut resolved = Vec::with_capacity(requests.len());
    for r in &requests {
        resolved.push(phone_jid(&client, &r.jid, None).await);
    }
    let keys: Vec<String> = requests
        .iter()
        .zip(&resolved)
        .map(|(r, phone)| {
            phone
                .as_ref()
                .map_or_else(|| r.jid.to_non_ad().to_string(), |j| j.to_string())
        })
        .collect();
    let names = contact_names(device, keys.clone()).await;

    Ok(requests
        .iter()
        .zip(&resolved)
        .zip(&keys)
        .map(|((r, phone), key)| JoinRequestItem {
            jid: r.jid.to_string(),
            phone_number: phone
                .as_ref()
                .map(|j| j.user.to_string())
                .unwrap_or_default(),
            display_name: names.get(key).cloned().unwrap_or_default(),
            requested_at: format_go_time(r.request_time.unwrap_or(0) as i64),
        })
        .collect())
}

pub async fn manage_join_requests(
    device: &DeviceInstance,
    req: ParticipantRequest,
    action: RequestAction,
) -> ApiResult<Vec<ParticipantStatus>> {
    group_and_participants(&req.group_id, &req.participants)?;
    let client = must_login(device)?;
    let group = group_jid(&client, &req.group_id).await?;
    let participants = participants_to_jids(&client, &req.participants).await?;
    let groups = client.groups();
    let changed = match action {
        RequestAction::Approve => {
            groups
                .approve_membership_requests(group, &participants)
                .await
        }
        RequestAction::Reject => {
            groups
                .reject_membership_requests(group, &participants)
                .await
        }
    }
    .map_err(ApiError::internal)?;
    let verb = action.as_str();
    Ok(changed
        .into_iter()
        .map(|p| match p.error {
            Some(code) => ParticipantStatus {
                participant: p.jid.to_string(),
                status: "error".into(),
                message: format!("Action {verb} failed (code {code})"),
                add_request: None,
            },
            None => ParticipantStatus {
                participant: p.jid.to_string(),
                status: "success".into(),
                message: format!("Action {verb} success"),
                add_request: None,
            },
        })
        .collect())
}
