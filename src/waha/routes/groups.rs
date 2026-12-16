//! `👥 Groups` (`/api/{session}/groups*`), after the GOWS engine.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Body, St,
    chatting::FileInput,
    profile::{chat_jid, require},
};
use crate::{
    usecase::send::must_login,
    wa::{
        Jid,
        jid::parse_jid,
        sdk::{
            GroupCreateOptions, GroupDescription, GroupLookupResult, GroupMetadata,
            GroupParticipantOptions, GroupSubject, MemberAddMode, MemberShareHistoryMode,
            MembershipApprovalMode, PreviousDescription, prelude::Client,
        },
    },
    waha::{
        error::{WahaError, WahaResult},
        groups, ids,
        session::{Session, Waha},
    },
};

pub fn routes() -> Router<Arc<Waha>> {
    const SEC: &str = "/api/{session}/groups/{id}/settings/security";
    Router::new()
        .route("/api/{session}/groups", post(create).get(list))
        .route("/api/{session}/groups/join-info", get(join_info))
        .route("/api/{session}/groups/join", post(join))
        .route("/api/{session}/groups/count", get(count))
        .route("/api/{session}/groups/refresh", post(refresh))
        .route(
            "/api/{session}/groups/{id}",
            get(one).delete(not_implemented),
        )
        .route("/api/{session}/groups/{id}/leave", post(leave))
        .route(
            "/api/{session}/groups/{id}/picture",
            get(picture).put(set_picture).delete(delete_picture),
        )
        .route("/api/{session}/groups/{id}/description", put(description))
        .route("/api/{session}/groups/{id}/subject", put(subject))
        .route(
            &format!("{SEC}/info-admin-only"),
            get(get_info_admin_only).put(set_info_admin_only),
        )
        .route(
            &format!("{SEC}/messages-admin-only"),
            get(get_messages_admin_only).put(set_messages_admin_only),
        )
        .route(
            &format!("{SEC}/member-add-mode"),
            get(get_member_add_mode).put(set_member_add_mode),
        )
        .route(
            &format!("{SEC}/member-share-history-mode"),
            get(get_share_history).put(set_share_history),
        )
        .route(
            &format!("{SEC}/membership-approval"),
            get(get_approval).put(set_approval),
        )
        .route(
            "/api/{session}/groups/{id}/participants/join-requests",
            get(join_requests),
        )
        .route(
            "/api/{session}/groups/{id}/participants/join-requests/approve",
            post(approve_requests),
        )
        .route(
            "/api/{session}/groups/{id}/participants/join-requests/reject",
            post(reject_requests),
        )
        .route("/api/{session}/groups/{id}/invite-code", get(invite_code))
        .route(
            "/api/{session}/groups/{id}/invite-code/revoke",
            post(revoke_invite_code),
        )
        .route("/api/{session}/groups/{id}/participants", get(participants))
        .route(
            "/api/{session}/groups/{id}/participants/",
            get(participants),
        )
        .route(
            "/api/{session}/groups/{id}/participants/v2",
            get(participants_v2),
        )
        .route("/api/{session}/groups/{id}/participants/v2/tags", get(tags))
        .route(
            "/api/{session}/groups/{id}/participants/v2/tags/my",
            get(my_tag).put(set_my_tag),
        )
        .route(
            "/api/{session}/groups/{id}/participants/v2/tags/{participant_id}",
            get(tag),
        )
        .route("/api/{session}/groups/{id}/participants/add", post(add))
        .route(
            "/api/{session}/groups/{id}/participants/remove",
            post(remove),
        )
        .route("/api/{session}/groups/{id}/admin/promote", post(promote))
        .route("/api/{session}/groups/{id}/admin/demote", post(demote))
}

/// GOWS cannot delete a group.
async fn not_implemented() -> WahaError {
    WahaError::not_implemented()
}

/// A handler that returned `undefined` in WAHA: 200 with no body.
fn empty() -> Response {
    StatusCode::OK.into_response()
}

fn bad(message: Vec<String>) -> WahaError {
    WahaError::object(
        StatusCode::BAD_REQUEST,
        json!({"statusCode": 400, "message": message, "error": "Bad Request"}),
    )
}

fn bool_field(name: &str, value: Option<&Value>) -> WahaResult<bool> {
    match value {
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Null) | None => Err(bad(vec![
            format!("{name} should not be empty"),
            format!("{name} must be a boolean value"),
        ])),
        Some(_) => Err(bad(vec![format!("{name} must be a boolean value")])),
    }
}

async fn client_of(waha: &Waha, name: &str) -> WahaResult<(Arc<Session>, Arc<Client>)> {
    let session = waha.working(name).await?;
    let client = must_login(&session.device)?;
    Ok((session, client))
}

fn group(id: &str) -> WahaResult<Jid> {
    chat_jid(id)
}

async fn metadata(client: &Client, id: &str) -> WahaResult<GroupMetadata> {
    client
        .groups()
        .fetch_metadata(&group(id)?)
        .await
        .map_err(WahaError::internal)
}

/// WAHA participant ids (`123@c.us`, `123@lid`) as JIDs.
fn participant_jids(list: &[Participant]) -> WahaResult<Vec<Jid>> {
    list.iter()
        .map(|p| parse_jid(&ids::to_jid(&p.id)).map_err(WahaError::bad_request))
        .collect()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Participant {
    id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateRequest {
    name: Option<String>,
    participants: Option<Vec<Participant>>,
}

/// `POST /groups` → the new group's whatsmeow `GroupInfo`.
async fn create(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<CreateRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    require(&[
        ("name", req.name.as_deref().is_some_and(|n| !n.is_empty())),
        ("participants", req.participants.is_some()),
    ])?;
    let jids = participant_jids(&req.participants.unwrap_or_default())?;
    let (session, client) = client_of(&waha, &name).await?;
    let options = GroupCreateOptions::builder()
        .subject(req.name.unwrap_or_default())
        .participants(jids.into_iter().map(GroupParticipantOptions::new).collect())
        .finish();
    let created = client
        .groups()
        .create_group(options)
        .await
        .map_err(WahaError::internal)?;
    session.touch();
    Ok((
        StatusCode::CREATED,
        Json(groups::group_info(&created.metadata)),
    ))
}

/// WAHA `parseGroupInviteLink`: a link or a bare code.
fn invite_code_of(raw: &str) -> String {
    let raw = raw.trim();
    let code = raw
        .rsplit_once("chat.whatsapp.com/")
        .map_or(raw, |(_, code)| code);
    let code = code.split(['?', '#']).next().unwrap_or(code);
    code.trim_end_matches('/').to_owned()
}

fn query_value(raw: &Option<String>, key: &str) -> Option<String> {
    url::form_urlencoded::parse(raw.as_deref().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn join_info(
    State(waha): St,
    Path(name): Path<String>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let code = query_value(&raw, "code").unwrap_or_default();
    require(&[("code", !code.is_empty())])?;
    let (_, client) = client_of(&waha, &name).await?;
    let meta = client
        .groups()
        .get_invite_info(&invite_code_of(&code))
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(groups::group_info(&meta)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct JoinRequest {
    code: String,
}

async fn join(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<JoinRequest>,
) -> WahaResult<Json<Value>> {
    require(&[("code", !req.code.is_empty())])?;
    let (session, client) = client_of(&waha, &name).await?;
    let joined = client
        .groups()
        .join_with_invite_code(&invite_code_of(&req.code))
        .await
        .map_err(WahaError::internal)?;
    session.touch();
    Ok(Json(json!({"id": joined.group_jid().to_string()})))
}

/// All groups we are in, as whatsmeow `GroupInfo`.
async fn all_groups(client: &Client) -> WahaResult<Vec<Value>> {
    let overviews = client
        .groups()
        .list_participating()
        .await
        .map_err(WahaError::internal)?;
    let ids: Vec<Jid> = overviews.iter().map(|o| o.id.clone()).collect();
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(crate::usecase::group::BATCH_LIMIT) {
        for found in client
            .groups()
            .fetch_metadata_batch(chunk)
            .await
            .map_err(WahaError::internal)?
        {
            match found {
                GroupLookupResult::Found(meta) => out.push(groups::group_info(&meta)),
                GroupLookupResult::Truncated { id, .. } => {
                    let subject = overviews
                        .iter()
                        .find(|o| o.id == id)
                        .and_then(|o| o.subject.as_deref());
                    out.push(groups::group_info_overview(&id, subject));
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// `GET /groups`: sorted by `id`/`subject`, paginated, `exclude=participants`.
async fn list(
    State(waha): St,
    Path(name): Path<String>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(raw.as_deref().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let first = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let sort_key = match first("sortBy") {
        None | Some("") => None,
        Some("id") => Some("JID"),
        Some("subject") => Some("Name"),
        Some(_) => {
            return Err(bad(vec![
                "sortBy must be one of the following values: id, subject".into(),
            ]));
        }
    };
    let desc = match first("sortOrder") {
        None | Some("") | Some("asc") => false,
        Some("desc") => true,
        Some(_) => {
            return Err(bad(vec![
                "sortOrder must be one of the following values: desc, asc".into(),
            ]));
        }
    };
    let number = |key: &str| -> WahaResult<Option<usize>> {
        match first(key).filter(|v| !v.is_empty()) {
            None => Ok(None),
            Some(v) => v
                .parse::<f64>()
                .map(|n| Some(n.max(0.0) as usize))
                .map_err(|_| {
                    bad(vec![format!(
                        "{key} must be a number conforming to the specified constraints"
                    )])
                }),
        }
    };
    let limit = number("limit")?;
    let offset = number("offset")?.unwrap_or(0);
    let exclude: Vec<&str> = pairs
        .iter()
        .filter(|(k, _)| k == "exclude" || k == "exclude[]")
        .flat_map(|(_, v)| v.split(','))
        .collect();
    if let Some(bad_value) = exclude.iter().find(|v| !["", "participants"].contains(v)) {
        let _ = bad_value;
        return Err(bad(vec![
            "each value in exclude must be one of the following values: , participants".into(),
        ]));
    }
    let (_, client) = client_of(&waha, &name).await?;
    let mut rows = all_groups(&client).await?;
    if let Some(key) = sort_key {
        rows.sort_by(|a, b| {
            let (a, b) = (a[key].as_str().unwrap_or(""), b[key].as_str().unwrap_or(""));
            a.cmp(b)
        });
        if desc {
            rows.reverse();
        }
    }
    let mut rows: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(limit.unwrap_or(usize::MAX))
        .collect();
    if exclude.contains(&"participants") {
        for row in &mut rows {
            if let Some(obj) = row.as_object_mut() {
                obj.remove("Participants");
            }
        }
    }
    Ok(Json(Value::Array(rows)))
}

async fn count(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(&waha, &name).await?;
    let overviews = client
        .groups()
        .list_participating()
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(json!({"count": overviews.len()})))
}

/// `POST /groups/refresh`: fetch the list again from the server.
async fn refresh(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(&waha, &name).await?;
    client
        .groups()
        .list_participating()
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(json!({"success": true})))
}

async fn one(State(waha): St, Path((name, id)): Path<(String, String)>) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(&waha, &name).await?;
    Ok(Json(groups::group_info(&metadata(&client, &id).await?)))
}

async fn leave(State(waha): St, Path((name, id)): Path<(String, String)>) -> WahaResult<Response> {
    let (session, client) = client_of(&waha, &name).await?;
    client
        .groups()
        .leave(group(&id)?)
        .await
        .map_err(WahaError::internal)?;
    session.touch();
    Ok(empty())
}

async fn picture(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let refresh = match query_value(&raw, "refresh").as_deref() {
        None | Some("" | "false" | "0") => false,
        Some("true" | "1") => true,
        Some(_) => return Err(bad(vec!["refresh must be a boolean value".into()])),
    };
    let session = waha.working(&name).await?;
    Ok(Json(json!({"url": session.picture(&id, refresh).await})))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PictureRequest {
    file: Option<FileInput>,
}

async fn set_picture(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<PictureRequest>,
) -> WahaResult<Json<Value>> {
    let file = req
        .file
        .ok_or_else(|| bad(vec!["file should not be empty".into()]))?;
    let session = waha.working(&name).await?;
    let upload = file.load(crate::media::MAX_IMAGE_SIZE).await?;
    crate::usecase::group::set_photo(&session.device, &ids::to_jid(&id), Some(upload), false)
        .await?;
    session.pictures.forget(&ids::to_jid(&id));
    Ok(Json(json!({"success": true})))
}

async fn delete_picture(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let (session, client) = client_of(&waha, &name).await?;
    client
        .groups()
        .remove_profile_picture(group(&id)?)
        .await
        .map_err(WahaError::internal)?;
    session.pictures.forget(&ids::to_jid(&id));
    Ok(Json(json!({"success": true})))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DescriptionRequest {
    description: Option<String>,
}

async fn description(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<DescriptionRequest>,
) -> WahaResult<Response> {
    let text = req
        .description
        .ok_or_else(|| bad(vec!["description must be a string".into()]))?;
    let (_, client) = client_of(&waha, &name).await?;
    let description = if text.is_empty() {
        None
    } else {
        Some(GroupDescription::new(text).map_err(|e| WahaError::bad_request(e.to_string()))?)
    };
    client
        .groups()
        .set_description(group(&id)?, description, PreviousDescription::Resolve)
        .await
        .map_err(WahaError::internal)?;
    Ok(empty())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SubjectRequest {
    subject: Option<String>,
}

async fn subject(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<SubjectRequest>,
) -> WahaResult<Response> {
    let text = req
        .subject
        .ok_or_else(|| bad(vec!["subject must be a string".into()]))?;
    let (_, client) = client_of(&waha, &name).await?;
    let subject = GroupSubject::new(text).map_err(|e| WahaError::bad_request(e.to_string()))?;
    client
        .groups()
        .set_subject(group(&id)?, subject)
        .await
        .map_err(WahaError::internal)?;
    Ok(empty())
}

type Setting = WahaResult<Json<Value>>;

async fn get_info_admin_only(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(json!({"adminsOnly": meta.is_locked})))
}

async fn set_info_admin_only(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<Value>,
) -> WahaResult<Response> {
    let value = bool_field("adminsOnly", req.get("adminsOnly"))?;
    let (_, client) = client_of(&waha, &name).await?;
    client
        .groups()
        .set_locked(group(&id)?, value)
        .await
        .map_err(WahaError::internal)?;
    Ok(empty())
}

async fn get_messages_admin_only(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(json!({"adminsOnly": meta.is_announcement})))
}

async fn set_messages_admin_only(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<Value>,
) -> WahaResult<Response> {
    let value = bool_field("adminsOnly", req.get("adminsOnly"))?;
    let (_, client) = client_of(&waha, &name).await?;
    client
        .groups()
        .set_announce(group(&id)?, value)
        .await
        .map_err(WahaError::internal)?;
    Ok(empty())
}

async fn get_member_add_mode(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(json!({
        "membersCanAddNewMember": meta.member_add_mode == Some(MemberAddMode::AllMemberAdd),
    })))
}

async fn set_member_add_mode(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<Value>,
) -> WahaResult<Response> {
    let value = bool_field("membersCanAddNewMember", req.get("membersCanAddNewMember"))?;
    let (_, client) = client_of(&waha, &name).await?;
    let mode = if value {
        MemberAddMode::AllMemberAdd
    } else {
        MemberAddMode::AdminAdd
    };
    client
        .groups()
        .set_member_add_mode(group(&id)?, mode)
        .await
        .map_err(WahaError::internal)?;
    Ok(empty())
}

async fn get_share_history(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(json!({
        "membersCanShareHistory":
            meta.member_share_history_mode == Some(MemberShareHistoryMode::AllMemberShare),
    })))
}

async fn set_share_history(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<Value>,
) -> Setting {
    let value = bool_field("membersCanShareHistory", req.get("membersCanShareHistory"))?;
    let (_, client) = client_of(&waha, &name).await?;
    let mode = if value {
        MemberShareHistoryMode::AllMemberShare
    } else {
        MemberShareHistoryMode::AdminShare
    };
    client
        .groups()
        .set_member_share_history_mode(&group(&id)?, mode)
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(json!(true)))
}

async fn get_approval(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(
        json!({"newMembersApprovalRequired": meta.membership_approval}),
    ))
}

async fn set_approval(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<Value>,
) -> Setting {
    let value = bool_field(
        "newMembersApprovalRequired",
        req.get("newMembersApprovalRequired"),
    )?;
    let (_, client) = client_of(&waha, &name).await?;
    let mode = if value {
        MembershipApprovalMode::On
    } else {
        MembershipApprovalMode::Off
    };
    client
        .groups()
        .set_membership_approval(group(&id)?, mode)
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(json!(true)))
}

async fn join_requests(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let list = client
        .groups()
        .get_membership_requests(group(&id)?)
        .await
        .map_err(WahaError::internal)?;
    Ok(Json(Value::Array(
        list.iter().map(groups::join_request).collect(),
    )))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ParticipantsRequest {
    participants: Option<Vec<Participant>>,
}

impl ParticipantsRequest {
    fn jids(self) -> WahaResult<Vec<Jid>> {
        require(&[("participants", self.participants.is_some())])?;
        participant_jids(&self.participants.unwrap_or_default())
    }
}

#[derive(Debug, Clone, Copy)]
enum Change {
    Add,
    Remove,
    Promote,
    Demote,
    Approve,
    Reject,
}

async fn change(
    waha: &Waha,
    name: &str,
    id: &str,
    req: ParticipantsRequest,
    what: Change,
) -> Setting {
    let jids = req.jids()?;
    let (session, client) = client_of(waha, name).await?;
    let gid = group(id)?;
    let g = client.groups();
    let results = match what {
        Change::Add => g.add_participants(gid, &jids).await,
        Change::Remove => g.remove_participants(gid, &jids).await,
        Change::Promote => g.promote_participants(gid, &jids).await,
        Change::Demote => g.demote_participants(gid, &jids).await,
        Change::Approve => g.approve_membership_requests(gid, &jids).await,
        Change::Reject => g.reject_membership_requests(gid, &jids).await,
    }
    .map_err(WahaError::internal)?;
    session.touch();
    let render = match what {
        Change::Approve | Change::Reject => groups::join_request_result,
        _ => groups::change_result,
    };
    Ok(Json(Value::Array(results.iter().map(render).collect())))
}

macro_rules! change_route {
    ($name:ident, $what:expr) => {
        async fn $name(
            State(waha): St,
            Path((name, id)): Path<(String, String)>,
            Body(req): Body<ParticipantsRequest>,
        ) -> Setting {
            change(&waha, &name, &id, req, $what).await
        }
    };
}

change_route!(add, Change::Add);
change_route!(remove, Change::Remove);
change_route!(promote, Change::Promote);
change_route!(demote, Change::Demote);
change_route!(approve_requests, Change::Approve);
change_route!(reject_requests, Change::Reject);

/// The invite link as plain text (WAHA returns the bare string).
fn text(body: String) -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

async fn invite_code(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Response> {
    let (_, client) = client_of(&waha, &name).await?;
    let link = client
        .groups()
        .get_invite_link(group(&id)?, false)
        .await
        .map_err(WahaError::internal)?;
    Ok(text(link))
}

async fn revoke_invite_code(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Response> {
    let (_, client) = client_of(&waha, &name).await?;
    let link = client
        .groups()
        .get_invite_link(group(&id)?, true)
        .await
        .map_err(WahaError::internal)?;
    Ok(text(link))
}

/// v1: whatsmeow's `Participants` as they are.
async fn participants(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(Value::Array(
        meta.participants
            .iter()
            .map(groups::participant_raw)
            .collect(),
    )))
}

async fn participants_v2(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (_, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(Value::Array(groups::participants_v2(&meta))))
}

async fn tags(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (session, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(Value::Array(session.tags.merged(&meta))))
}

async fn tag(
    State(waha): St,
    Path((name, id, participant)): Path<(String, String, String)>,
) -> Setting {
    let (session, client) = client_of(&waha, &name).await?;
    let meta = metadata(&client, &id).await?;
    Ok(Json(session.tags.one(&meta, &participant)))
}

/// Our own tag: GOWS asks by our LID, else our phone number.
async fn my_tag(State(waha): St, Path((name, id)): Path<(String, String)>) -> Setting {
    let (session, client) = client_of(&waha, &name).await?;
    let me = session
        .me()
        .ok_or_else(|| WahaError::internal("Session is not connected, my id is unknown"))?;
    let mine = me["lid"]
        .as_str()
        .or(me["id"].as_str())
        .unwrap_or_default()
        .to_owned();
    let meta = metadata(&client, &id).await?;
    Ok(Json(session.tags.one(&meta, &mine)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TagRequest {
    tag: Option<String>,
}

async fn set_my_tag(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Body(req): Body<TagRequest>,
) -> Setting {
    let (session, client) = client_of(&waha, &name).await?;
    let tag = req.tag.unwrap_or_default();
    client
        .groups()
        .update_member_label(group(&id)?, tag.clone())
        .await
        .map_err(WahaError::internal)?;
    // Our own tag message is not echoed back: remember it here.
    let me = session.me().unwrap_or_default();
    if let Some(mine) = me["lid"].as_str().or(me["id"].as_str()) {
        let tag = Some(tag).filter(|t| !t.is_empty());
        session
            .tags
            .record(&ids::to_jid(&id), mine, tag, chrono::Utc::now().timestamp());
    }
    Ok(Json(json!(true)))
}

#[cfg(test)]
mod tests {
    use super::invite_code_of;

    #[test]
    fn invite_codes() {
        assert_eq!(invite_code_of("AbCd123"), "AbCd123");
        assert_eq!(
            invite_code_of("https://chat.whatsapp.com/AbCd123"),
            "AbCd123"
        );
        assert_eq!(
            invite_code_of("https://chat.whatsapp.com/AbCd123/?lang=en"),
            "AbCd123"
        );
    }
}
