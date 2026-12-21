//! `POST /message/{message_id}/poll-vote` (GOWA v10.5.0 `PollVote`).

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

use super::{GenericResponse, stored};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    storage::chat::PollDefinition,
    usecase::send::{must_login, resolve_recipient},
    wa::{Jid, jid},
};

/// GOWA `PollVoteRequest`. `options: null` (or omitted) is refused; an
/// empty list withdraws the vote.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct PollVoteRequest {
    pub phone: String,
    pub options: Option<Vec<String>>,
}

/// GOWA `ValidatePollVote` (ozzo; `Each` errors nest as `(0: ...)`).
fn validate(message_id: &str, req: &PollVoteRequest) -> ApiResult<()> {
    let mut errors: BTreeMap<&str, String> = BTreeMap::new();
    if req.phone.is_empty() {
        errors.insert("phone", "cannot be blank".into());
    }
    if message_id.is_empty() {
        errors.insert("message_id", "cannot be blank".into());
    }
    match &req.options {
        None => {
            errors.insert("options", "is required".into());
        }
        Some(options) => {
            let mut blank: Vec<String> = options
                .iter()
                .enumerate()
                .filter(|(_, o)| o.is_empty())
                .map(|(i, _)| i.to_string())
                .collect();
            // ozzo sorts the nested keys as strings.
            blank.sort();
            if !blank.is_empty() {
                let nested = blank
                    .iter()
                    .map(|i| format!("{i}: cannot be blank"))
                    .collect::<Vec<_>>()
                    .join("; ");
                errors.insert("options", format!("({nested}.)"));
            }
        }
    }
    crate::usecase::chat::ozzo(errors)
}

/// GOWA `checkPollOptions`.
fn check_options(poll: &PollDefinition, options: &[String]) -> ApiResult<()> {
    if poll.selectable_option_count > 0 && options.len() > poll.selectable_option_count as usize {
        return Err(ApiError::validation(
            "too many options selected for this poll",
        ));
    }
    let mut available: HashSet<&str> = poll.options.iter().map(|o| o.name.as_str()).collect();
    for option in options {
        if !available.remove(option.as_str()) {
            return Err(ApiError::validation(
                "poll options must be distinct and match the original names",
            ));
        }
    }
    Ok(())
}

/// The other address of a chat: LID for a phone JID and back.
async fn counterpart(client: &crate::wa::sdk::prelude::Client, chat: &Jid) -> Option<Jid> {
    let bare = chat.to_non_ad();
    let entry = client.get_lid_pn_entry(&bare).await.ok().flatten()?;
    Some(if bare.is_lid() {
        Jid::pn(&*entry.phone_number)
    } else if jid::is_pn_user(&bare) {
        Jid::lid(&*entry.lid)
    } else {
        return None;
    })
}

pub async fn poll_vote(
    device: &DeviceInstance,
    message_id: &str,
    mut req: PollVoteRequest,
) -> ApiResult<GenericResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    validate(message_id, &req)?;
    let options = req.options.unwrap_or_default();
    let client = must_login(device)?;
    let chat = resolve_recipient(&client, &req.phone).await?.to_non_ad();

    // GOWA `storedMessageKey`: the poll message may be stored under the
    // requested LID or under the chat's other address.
    let mut candidates = Vec::new();
    if req.phone.ends_with("@lid")
        && let Ok(requested) = jid::parse_jid(&req.phone)
    {
        candidates.push(requested.to_non_ad());
    }
    candidates.push(chat.clone());
    if let Some(other) = counterpart(&client, &chat).await {
        candidates.push(other);
    }
    candidates.dedup();
    let mut found = None;
    for candidate in &candidates {
        if stored(device, candidate, message_id).await?.is_some() {
            found = Some(candidate.clone());
            break;
        }
    }
    let Some(stored_chat) = found else {
        return Err(ApiError::validation(
            "message not found for current device and chat",
        ));
    };

    let partition = device.storage_partition();
    let mut poll = None;
    for candidate in &candidates {
        poll = device
            .chats()
            .poll(&partition, &candidate.to_string(), message_id)
            .await
            .map_err(|e| ApiError::internal(format!("look up poll: {e}")))?;
        if poll.is_some() {
            break;
        }
    }
    let Some(poll) = poll else {
        return Err(ApiError::validation(
            "poll not found for current device and chat",
        ));
    };
    check_options(&poll, &options)?;
    let creator: Option<Jid> = poll.creator_jid.parse().ok();
    let (Some(creator), false) = (creator, poll.secret.is_empty()) else {
        return Err(ApiError::validation(
            "poll secret unavailable for this device",
        ));
    };
    let sent = client
        .polls()
        .vote_raw(stored_chat, message_id, &creator, &poll.secret, &options)
        .await
        .map_err(ApiError::internal)?;
    Ok(GenericResponse {
        message_id: sent.message_id.to_string(),
        status: "Poll vote sent".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::chat::PollOption;

    #[test]
    fn validation_matches_gowa() {
        let req = |phone: &str, options: Option<Vec<&str>>| PollVoteRequest {
            phone: phone.into(),
            options: options.map(|o| o.into_iter().map(String::from).collect()),
        };
        let message = |id: &str, r: PollVoteRequest| validate(id, &r).unwrap_err().message;
        assert_eq!(
            message("", req("", None)),
            "message_id: cannot be blank; options: is required; phone: cannot be blank."
        );
        assert_eq!(
            message("P", req("628", Some(vec!["a", "", "b", ""]))),
            "options: (1: cannot be blank; 3: cannot be blank.)."
        );
        assert!(validate("P", &req("628", Some(vec![]))).is_ok());
    }

    #[test]
    fn options_must_match_the_poll() {
        let poll = PollDefinition {
            options: vec![PollOption::new("Pizza"), PollOption::new("Sushi")],
            selectable_option_count: 1,
            ..Default::default()
        };
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_options(&poll, &names(&["Sushi"])).is_ok());
        assert!(check_options(&poll, &[]).is_ok());
        assert_eq!(
            check_options(&poll, &names(&["Pizza", "Sushi"]))
                .unwrap_err()
                .message,
            "too many options selected for this poll"
        );
        assert_eq!(
            check_options(&poll, &names(&["Ramen"]))
                .unwrap_err()
                .message,
            "poll options must be distinct and match the original names"
        );
        let multi = PollDefinition {
            selectable_option_count: 0,
            ..poll
        };
        assert!(check_options(&multi, &names(&["Pizza", "Pizza"])).is_err());
    }
}
