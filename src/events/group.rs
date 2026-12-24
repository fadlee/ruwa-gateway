//! Group (`group.*`) webhook envelopes.

use serde_json::{Map, Value, json};

use super::{GROUP_INFO, GROUP_JOINED, GROUP_PARTICIPANTS, Resolver, normalize, rfc3339};
use crate::wa::{
    Jid, Server,
    metadata::{insert_filled, insert_some},
    sdk::wacore::{
        stanza::groups::{GroupNotification, GroupNotificationAction},
        types::events::PictureUpdate,
    },
};

pub(super) fn group_envelope(
    event: &str,
    device_id: &str,
    ts: i64,
    payload: Value,
) -> Map<String, Value> {
    let mut env = Map::new();
    env.insert("event".into(), event.into());
    env.insert("payload".into(), payload);
    env.insert("timestamp".into(), rfc3339(ts).into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    env
}

/// JIDs as GOWA `jidsToStrings`: LID → phone number when known, non-AD.
async fn jid_strings<R: Resolver>(r: &R, jids: &[Jid]) -> Vec<String> {
    let mut out = Vec::with_capacity(jids.len());
    for jid in jids {
        out.push(normalize(r, jid).await.to_string());
    }
    out
}

/// `group.participants` (`join` | `leave` | `promote` | `demote`).
pub async fn group_participants_envelope<R: Resolver>(
    r: &R,
    group: &Jid,
    kind: &str,
    jids: &[Jid],
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let payload = json!({
        "chat_id": group.to_non_ad().to_string(),
        "type": kind,
        "jids": jid_strings(r, jids).await,
    });
    group_envelope(GROUP_PARTICIPANTS, device_id, ts, payload)
}

/// The phone-number JID WhatsApp sent next to a LID, else the other JID
/// resolved when possible (GOWA `preferPhoneJID`).
async fn prefer_phone<R: Resolver>(r: &R, pn: Option<&Jid>, other: Option<&Jid>) -> Option<String> {
    match (pn, other) {
        (Some(pn), _) => Some(pn.to_non_ad().to_string()),
        (None, Some(other)) => Some(normalize(r, other).await.to_string()),
        (None, None) => None,
    }
}

/// One `group.info` for every setting changed in a notification, listed in
/// `changes` (GOWA `createGroupUpdatePayload`). `None` when it only changed
/// participants.
pub async fn group_info_envelope<R: Resolver>(
    r: &R,
    n: &GroupNotification,
    device_id: &str,
) -> Option<Map<String, Value>> {
    use GroupNotificationAction as A;
    /// The order GOWA lists them in.
    const ORDER: [&str; 9] = [
        "name",
        "topic",
        "locked",
        "announce",
        "ephemeral",
        "join_approval",
        "invite_link",
        "deleted",
        "suspended",
    ];
    let mut p = Map::new();
    let mut changed = Vec::new();
    for action in &n.actions {
        let change = match action {
            A::Subject {
                subject,
                subject_owner,
                subject_owner_pn,
                ..
            } => {
                p.insert("name".into(), subject.clone().into());
                let set_by =
                    prefer_phone(r, subject_owner_pn.as_ref(), subject_owner.as_ref()).await;
                insert_some(&mut p, "name_set_by", set_by);
                "name"
            }
            A::Description { description, .. } => {
                p.insert(
                    "topic".into(),
                    description.clone().unwrap_or_default().into(),
                );
                p.insert("topic_deleted".into(), description.is_none().into());
                let set_by = prefer_phone(r, None, n.participant.as_ref()).await;
                insert_some(&mut p, "topic_set_by", set_by);
                "topic"
            }
            A::Locked { .. } | A::Unlocked => {
                let locked = matches!(action, A::Locked { .. });
                p.insert("locked".into(), locked.into());
                "locked"
            }
            A::Announce | A::NotAnnounce => {
                let announce = matches!(action, A::Announce);
                p.insert("announce".into(), announce.into());
                "announce"
            }
            A::Ephemeral { expiration, .. } => {
                p.insert("disappearing_timer".into(), (*expiration).into());
                "ephemeral"
            }
            A::MembershipApprovalMode { enabled, .. } => {
                p.insert("join_approval_required".into(), (*enabled).into());
                "join_approval"
            }
            A::Invite { code, .. } => {
                let link = format!("https://chat.whatsapp.com/{code}");
                p.insert("invite_link".into(), link.into());
                "invite_link"
            }
            A::Delete { reason, .. } => {
                p.insert("deleted".into(), true.into());
                insert_filled(&mut p, "delete_reason", reason);
                "deleted"
            }
            A::Suspended | A::Unsuspended => {
                let suspended = matches!(action, A::Suspended);
                p.insert("suspended".into(), suspended.into());
                "suspended"
            }
            _ => continue,
        };
        changed.push(change);
    }
    if changed.is_empty() {
        return None;
    }
    let changes: Vec<&str> = ORDER
        .into_iter()
        .filter(|change| changed.contains(change))
        .collect();
    p.insert("changes".into(), changes.into());
    p.insert("chat_id".into(), n.group_jid.to_non_ad().to_string().into());
    let changed_by = prefer_phone(r, n.participant_pn.as_ref(), n.participant.as_ref()).await;
    insert_some(&mut p, "changed_by", changed_by);
    let ts = i64::try_from(n.timestamp).unwrap_or_default();
    Some(group_envelope(GROUP_INFO, device_id, ts, Value::Object(p)))
}

/// `group.info` for a new or removed group photo; `None` for the photo of a
/// user (GOWA `createGroupPicturePayload`).
pub async fn group_picture_envelope<R: Resolver>(
    r: &R,
    update: &PictureUpdate,
    device_id: &str,
) -> Option<Map<String, Value>> {
    if update.jid.server != Server::Group {
        return None;
    }
    let mut p = Map::new();
    p.insert("chat_id".into(), update.jid.to_non_ad().to_string().into());
    p.insert("changes".into(), json!(["picture"]));
    p.insert("picture_removed".into(), update.removed.into());
    if !update.removed {
        insert_filled(&mut p, "picture_id", &update.picture_id);
    }
    let changed_by = prefer_phone(r, None, update.author.as_ref()).await;
    insert_some(&mut p, "changed_by", changed_by);
    let ts = update.timestamp.as_secs();
    Some(group_envelope(GROUP_INFO, device_id, ts, Value::Object(p)))
}

/// `group.joined`: this account was added to (or created) a group.
pub fn group_joined_envelope(
    group: &Jid,
    own: &Jid,
    reason: &str,
    group_name: &str,
    device_id: &str,
    ts: i64,
) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("chat_id".into(), group.to_non_ad().to_string().into());
    p.insert("type".into(), "join".into());
    p.insert("jids".into(), json!([own.to_non_ad().to_string()]));
    p.insert("reason".into(), reason.into());
    if !group_name.is_empty() {
        p.insert("group_name".into(), group_name.into());
    }
    group_envelope(GROUP_JOINED, device_id, ts, Value::Object(p))
}
