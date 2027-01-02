//! Polls in `ruwa waha`: every poll a session sees (sent or received) is
//! kept with its secret, so incoming votes can be opened into `poll.vote`
//! (`poll.vote.failed` when they cannot) and `POST /api/sendPollVote` can
//! cast one. GOWS keeps the same in its own store.

use serde_json::{Value, json};

use super::{
    events::{Me, OurKey},
    ids,
    session::{Session, Waha},
};
use crate::{
    events::IncomingMessage,
    storage::waha_session::WahaPoll,
    wa::{Jid, message as msgx, proto, sdk::wacore::poll::PollVoteCiphertext},
};

/// Options and secret of a poll creation message.
pub fn creation(message: &proto::Message) -> Option<(Vec<String>, Vec<u8>)> {
    let base = msgx::unwrap(message);
    let poll = [
        &base.poll_creation_message,
        &base.poll_creation_message_v2,
        &base.poll_creation_message_v3,
        &base.poll_creation_message_v5,
        &base.poll_creation_message_v6,
    ]
    .into_iter()
    .find_map(|p| p.as_option())?;
    let secret = [message, base]
        .into_iter()
        .find_map(|m| {
            m.message_context_info
                .as_option()
                .and_then(|i| i.message_secret.clone())
        })
        .filter(|s| !s.is_empty())?;
    let options = poll
        .options
        .iter()
        .filter_map(|o| o.option_name.clone())
        .collect();
    Some((options, secret))
}

/// Keep a poll creation message for later votes.
pub async fn remember(waha: &Waha, session: &Session, m: &IncomingMessage) {
    let Some((options, secret)) = creation(&m.message) else {
        return;
    };
    let creator = if m.is_from_me {
        session
            .device
            .client()
            .and_then(|c| c.pn())
            .map(|j| j.to_non_ad().to_string())
            .unwrap_or_else(|| m.sender.to_non_ad().to_string())
    } else {
        m.sender.to_non_ad().to_string()
    };
    let poll = WahaPoll {
        device_id: session.name.clone(),
        message_id: m.id.clone(),
        chat_jid: m.chat.to_non_ad().to_string(),
        creator_jid: creator,
        from_me: m.is_from_me,
        secret,
        options: serde_json::to_string(&options).unwrap_or_else(|_| "[]".into()),
        created_at: m.timestamp,
    };
    if let Err(error) = waha.store.save_poll(poll).await {
        tracing::warn!(session = %session.name, %error, "failed to keep poll");
    }
}

/// A decoded vote, ready for its payload.
pub struct Vote<'a> {
    pub message: &'a IncomingMessage,
    pub poll: OurKey,
    /// Option names; `None` when the vote could not be opened.
    pub selected: Option<Vec<String>>,
    pub timestamp_ms: i64,
}

/// `PollVotePayload` (GOWS `toPollVotePayload`).
pub fn vote_payload(vote: &Vote<'_>, me: &Me) -> Value {
    let m = vote.message;
    let chat = m.chat.to_string();
    let sender = m.sender.to_string();
    let is_group = ids::has_participant(&chat);
    let participant = is_group.then(|| ids::to_cus(&sender));
    json!({
        "poll": vote.poll.destination(me),
        "vote": {
            "id": ids::build_message_id(&chat, &m.id, m.is_from_me, is_group, &sender),
            "from": ids::to_cus(&chat),
            "fromMe": m.is_from_me,
            "to": participant,
            "participant": participant,
            "selectedOptions": vote.selected,
            "timestamp": vote.timestamp_ms,
        },
        "_data": {
            "Info": {
                "ID": m.id,
                "Chat": chat,
                "Sender": sender,
                "IsFromMe": m.is_from_me,
                "IsGroup": is_group,
            },
            "Votes": vote.selected,
        },
    })
}

/// Option names whose SHA-256 is among `hashes`, in poll order.
pub fn names_for(options: &[String], hashes: &[Vec<u8>]) -> Vec<String> {
    options
        .iter()
        .filter(|name| {
            let hash = crate::wa::sdk::wacore::poll::compute_option_hash(name);
            hashes.iter().any(|h| h.as_slice() == hash.as_slice())
        })
        .cloned()
        .collect()
}

/// An incoming vote → `poll.vote` or `poll.vote.failed`.
pub async fn on_vote(waha: &Waha, session: &Session, m: &IncomingMessage, me: &Me) {
    let base = msgx::unwrap(&m.message);
    let Some(update) = base.poll_update_message.as_option() else {
        return;
    };
    let Some(key) = update.poll_creation_message_key.as_option() else {
        return;
    };
    let chat = m.chat.to_string();
    let poll_key = OurKey::new(key, me, &chat);
    let selected = open(waha, session, m, update, &poll_key).await;
    let vote = Vote {
        message: m,
        poll: poll_key,
        selected,
        timestamp_ms: update.sender_timestamp_ms.unwrap_or(m.timestamp * 1000),
    };
    let event = if vote.selected.is_some() {
        "poll.vote"
    } else {
        "poll.vote.failed"
    };
    waha.emit(session, event, vote_payload(&vote, me));
}

async fn open(
    waha: &Waha,
    session: &Session,
    m: &IncomingMessage,
    update: &proto::message::PollUpdateMessage,
    poll_key: &OurKey,
) -> Option<Vec<String>> {
    let client = session.device.client()?;
    let stored = waha.store.poll(&session.name, &poll_key.id).await.ok()??;
    let enc = update.vote.as_option()?;
    let ciphertext = PollVoteCiphertext {
        enc_payload: enc.enc_payload.as_deref()?,
        enc_iv: enc.enc_iv.as_deref()?,
    };
    let creator: Jid = stored.creator_jid.parse().ok()?;
    let secret = crate::wa::sdk::MessageSecret::try_from(stored.secret.as_slice()).ok()?;
    let hashes: Vec<Vec<u8>> = client
        .polls()
        .decrypt_vote_raw(ciphertext, &secret, &stored.message_id, &creator, &m.sender)
        .await
        .ok()?
        .into_iter()
        .map(|h| h.as_slice().to_vec())
        .collect();
    Some(names_for(&stored.option_names(), &hashes))
}
