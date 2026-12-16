//! `💬 Chats` (`/api/{session}/chats*`) and the deprecated `GET /api/messages`,
//! after the GOWS engine, served from the session's chat store. The store
//! keeps direct chats under the phone number; a `@lid` chat id is looked up
//! under its phone number as well (WAHA `merge`).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Body, St, profile::chat_jid};
use crate::{
    storage::chat::{Chat, ChatFilter, Message, MessageFilter},
    usecase::{
        chat::{ArchiveRequest, MarkReadRequest, archive, mark_read},
        message::{
            PhoneRequest, PinMessageRequest, UpdateRequest, downloadable_message, pin_message,
            revoke, unpin_message, update,
        },
        send::{must_login, resolve_recipient},
    },
    wa::jid::parse_jid,
    waha::{
        error::{WahaError, WahaResult},
        ids,
        message::{self, ACK_DEVICE},
        session::{Session, Waha},
    },
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/chats", get(list))
        .route(
            "/api/{session}/chats/overview",
            get(overview).post(overview_post),
        )
        .route(
            "/api/{session}/chats/{chat_id}",
            axum::routing::delete(not_implemented),
        )
        .route("/api/{session}/chats/{chat_id}/picture", get(picture))
        .route(
            "/api/{session}/chats/{chat_id}/messages",
            get(messages).delete(not_implemented),
        )
        .route("/api/{session}/chats/{chat_id}/messages/read", post(read))
        .route(
            "/api/{session}/chats/{chat_id}/messages/{message_id}",
            get(one_message).delete(delete_message).put(edit_message),
        )
        .route(
            "/api/{session}/chats/{chat_id}/messages/{message_id}/pin",
            post(pin),
        )
        .route(
            "/api/{session}/chats/{chat_id}/messages/{message_id}/unpin",
            post(unpin),
        )
        .route("/api/{session}/chats/{chat_id}/archive", post(archive_chat))
        .route(
            "/api/{session}/chats/{chat_id}/unarchive",
            post(unarchive_chat),
        )
        .route("/api/{session}/chats/{chat_id}/unread", post(unread))
        .route("/api/messages", get(deprecated_messages))
}

/// GOWS answers 501 for clearing and deleting chats.
async fn not_implemented() -> WahaError {
    WahaError::not_implemented()
}

fn bad_values(field: &str, values: &str) -> WahaError {
    WahaError::object(
        StatusCode::BAD_REQUEST,
        json!({
            "statusCode": 400,
            "message": [format!("{field} must be one of the following values: {values}")],
            "error": "Bad Request",
        }),
    )
}

/// WAHA `BooleanString` + `@IsBoolean()` for a query value.
pub(super) fn parse_bool(field: &str, raw: Option<&str>) -> WahaResult<Option<bool>> {
    match raw {
        None | Some("") => Ok(None),
        Some("true" | "True" | "1") => Ok(Some(true)),
        Some("false" | "False" | "0") => Ok(Some(false)),
        Some(_) => Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": [format!("{field} must be a boolean value")], "error": "Bad Request"}),
        )),
    }
}

fn parse_num(field: &str, raw: Option<&str>) -> WahaResult<Option<i64>> {
    match raw.filter(|r| !r.is_empty()) {
        None => Ok(None),
        Some(r) => r.parse::<f64>().map(|n| Some(n as i64)).map_err(|_| {
            WahaError::object(
                StatusCode::BAD_REQUEST,
                json!({"statusCode": 400, "message": [format!("{field} must be a number conforming to the specified constraints")], "error": "Bad Request"}),
            )
        }),
    }
}

/// Query pairs, keeping repeated keys (`ids=a&ids=b`).
fn pairs(raw: &Option<String>) -> Vec<(String, String)> {
    raw.as_deref()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default()
}

fn first<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn all<'a>(pairs: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    let bracket = format!("{key}[]");
    pairs
        .iter()
        .filter(|(k, _)| k == key || *k == bracket)
        .flat_map(|(_, v)| v.split(','))
        .filter(|v| !v.is_empty())
        .collect()
}

/// Store keys for a chat id: the chat itself, plus the phone number of a
/// LID chat.
async fn store_keys(session: &Session, chat_id: &str) -> WahaResult<Vec<String>> {
    let jid = chat_jid(chat_id)?.to_non_ad().to_string();
    let mut keys = vec![jid];
    if let Some(client) = session.device.client()
        && let Ok(pn) = resolve_recipient(&client, &ids::to_jid(chat_id), false).await
    {
        let pn = pn.to_non_ad().to_string();
        if !keys.contains(&pn) {
            keys.push(pn);
        }
    }
    Ok(keys)
}

/// `WAChat` (GOWS `toWAChat`).
fn chat_json(chat: &Chat) -> Value {
    json!({
        "id": ids::to_cus(&chat.jid),
        "name": Some(chat.name.clone()).filter(|n| !n.is_empty()),
        "conversationTimestamp": chat.last_message_time,
    })
}

async fn all_chats(session: &Session) -> WahaResult<Vec<Chat>> {
    must_login(&session.device)?;
    session
        .device
        .chats()
        .list_chats(ChatFilter {
            device_id: session.device.storage_partition(),
            ..Default::default()
        })
        .await
        .map_err(WahaError::internal)
}

fn paginate<T>(rows: Vec<T>, offset: Option<i64>, limit: Option<i64>) -> Vec<T> {
    let offset = offset.unwrap_or(0).max(0) as usize;
    let limit = limit.filter(|l| *l > 0).map_or(usize::MAX, |l| l as usize);
    rows.into_iter().skip(offset).take(limit).collect()
}

/// `GET /api/{session}/chats`: sorted by `id` unless asked otherwise.
async fn list(
    State(waha): St,
    Path(name): Path<String>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let q = pairs(&raw);
    let sort_by = match first(&q, "sortBy") {
        None | Some("") | Some("id") => "id",
        Some("conversationTimestamp") => "timestamp",
        Some("name") => "name",
        Some(_) => return Err(bad_values("sortBy", "conversationTimestamp, id, name")),
    };
    let desc = match first(&q, "sortOrder") {
        None | Some("") | Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err(bad_values("sortOrder", "desc, asc")),
    };
    let limit = parse_num("limit", first(&q, "limit"))?.or(Some(20));
    let offset = parse_num("offset", first(&q, "offset"))?;
    let session = waha.working(&name).await?;
    let mut chats = all_chats(&session).await?;
    sort_chats(&mut chats, sort_by, desc);
    Ok(Json(Value::Array(
        paginate(chats, offset, limit)
            .iter()
            .map(chat_json)
            .collect(),
    )))
}

fn sort_chats(chats: &mut [Chat], by: &str, desc: bool) {
    match by {
        "timestamp" => chats.sort_by_key(|c| c.last_message_time),
        "name" => chats.sort_by_key(|c| c.name.to_lowercase()),
        _ => chats.sort_by_key(|c| ids::to_cus(&c.jid)),
    }
    if desc {
        chats.reverse();
    }
}

/// The newest message of a chat as `WAMessage`, if any.
async fn last_message(session: &Session, chat: &str) -> WahaResult<Value> {
    let rows =
        stored_messages(session, &[chat.to_owned()], &Filters::default(), 0, Some(1)).await?;
    Ok(rows
        .first()
        .map(|m| Value::Object(wa(session, m)))
        .unwrap_or(Value::Null))
}

async fn summaries(
    session: &Session,
    ids_filter: Vec<String>,
    offset: Option<i64>,
    limit: Option<i64>,
) -> WahaResult<Value> {
    let mut chats = all_chats(session).await?;
    if !ids_filter.is_empty() {
        let wanted: Vec<String> = ids_filter.iter().map(|i| ids::to_cus(i)).collect();
        chats.retain(|c| wanted.contains(&ids::to_cus(&c.jid)));
    }
    sort_chats(&mut chats, "timestamp", true);
    let mut out = Vec::new();
    for chat in paginate(chats, offset, limit) {
        let picture = session.picture(&chat.jid, false).await;
        out.push(json!({
            "id": ids::to_cus(&chat.jid),
            "name": Some(chat.name.clone()).filter(|n| !n.is_empty()),
            "picture": picture,
            "lastMessage": last_message(session, &chat.jid).await?,
            "_chat": chat_json(&chat),
        }));
    }
    Ok(Value::Array(out))
}

/// `GET /api/{session}/chats/overview`: newest activity first, with
/// picture and last message.
async fn overview(
    State(waha): St,
    Path(name): Path<String>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let q = pairs(&raw);
    let limit = parse_num("limit", first(&q, "limit"))?.or(Some(20));
    let offset = parse_num("offset", first(&q, "offset"))?;
    let wanted = all(&q, "ids").into_iter().map(str::to_owned).collect();
    let session = waha.working(&name).await?;
    Ok(Json(summaries(&session, wanted, offset, limit).await?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct OverviewBody {
    pagination: Option<Value>,
    filter: Option<Value>,
}

async fn overview_post(
    State(waha): St,
    Path(name): Path<String>,
    Body(body): Body<OverviewBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let pagination = body.pagination.ok_or_else(|| {
        WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": ["pagination should not be empty"], "error": "Bad Request"}),
        )
    })?;
    let limit = pagination["limit"].as_i64().or(Some(20));
    let offset = pagination["offset"].as_i64();
    let wanted = body
        .filter
        .as_ref()
        .and_then(|f| f["ids"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let session = waha.working(&name).await?;
    Ok((
        StatusCode::CREATED,
        Json(summaries(&session, wanted, offset, limit).await?),
    ))
}

async fn picture(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let q = pairs(&raw);
    let refresh = parse_bool("refresh", first(&q, "refresh"))?.unwrap_or(false);
    let session = waha.working(&name).await?;
    Ok(Json(
        json!({"url": session.picture(&chat_id, refresh).await}),
    ))
}

/// `GetChatMessagesFilter`.
#[derive(Debug, Default, Clone)]
struct Filters {
    gte: Option<i64>,
    lte: Option<i64>,
    from_me: Option<bool>,
    ack: Option<i64>,
}

/// Messages of `keys`, newest first, `offset`/`limit` applied across them
/// (`None`: all of them).
async fn stored_messages(
    session: &Session,
    keys: &[String],
    f: &Filters,
    offset: i64,
    limit: Option<i64>,
) -> WahaResult<Vec<Message>> {
    // 0 is "no limit" in the store; the ack filter is applied after reading.
    let want = match limit {
        Some(l) if f.ack.is_none() => offset.max(0) + l.max(1),
        _ => 0,
    };
    let mut rows = Vec::new();
    for key in keys {
        let found = session
            .device
            .chats()
            .list_messages(MessageFilter {
                device_id: session.device.storage_partition(),
                chat_jid: key.clone(),
                limit: want,
                start_time: f.gte,
                end_time: f.lte,
                is_from_me: f.from_me,
                ..Default::default()
            })
            .await
            .map_err(WahaError::internal)?;
        rows.extend(found.into_iter().map(|r| r.message));
    }
    rows.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then(b.id.cmp(&a.id)));
    if let Some(ack) = f.ack {
        rows.retain(|m| ack_of(session, m) == ack);
    }
    let limit = limit.map_or(usize::MAX, |l| l.max(0) as usize);
    Ok(rows
        .into_iter()
        .skip(offset.max(0) as usize)
        .take(limit)
        .collect())
}

fn ack_of(session: &Session, m: &Message) -> i64 {
    if m.is_from_me {
        session.acks.get(&m.id).unwrap_or(message::ACK_SERVER)
    } else {
        ACK_DEVICE
    }
}

fn wa(session: &Session, m: &Message) -> Map<String, Value> {
    let me = session.device.jid();
    message::stored_wa_message(m, me.as_deref(), session.acks.get(&m.id))
}

/// `WAMessage` with media fetched into `/api/files` when asked.
async fn wa_with_media(
    waha: &Waha,
    session: &Session,
    m: &Message,
    download: bool,
    mimetypes: &[&str],
) -> Value {
    let mut out = wa(session, m);
    if download
        && out.get("hasMedia").and_then(Value::as_bool) == Some(true)
        && let Some(proto) = downloadable_message(m)
        && let Some(client) = session.device.client()
    {
        let wanted = mimetypes.is_empty()
            || message::media(&proto)
                .is_some_and(|info| mimetypes.iter().any(|t| info.mimetype.starts_with(t)));
        if wanted {
            let id = out["id"].as_str().unwrap_or_default().to_owned();
            if let Some(media) = message::download_media(
                &client,
                &proto,
                &id,
                &session.name,
                &waha.settings.files_dir,
                &waha.settings.base_url,
            )
            .await
            {
                out.insert("mediaUrl".into(), media["url"].clone());
                out.insert("media".into(), media);
            }
        }
    }
    Value::Object(out)
}

const ACKS: &str = "ERROR, PENDING, SERVER, DEVICE, READ, PLAYED";

fn ack_value(name: &str) -> Option<i64> {
    Some(match name {
        "ERROR" => message::ACK_ERROR,
        "PENDING" => message::ACK_PENDING,
        "SERVER" => message::ACK_SERVER,
        "DEVICE" => ACK_DEVICE,
        "READ" => message::ACK_READ,
        "PLAYED" => message::ACK_PLAYED,
        _ => return None,
    })
}

/// Query of the message list endpoints, validated before the session.
struct MessagesQuery {
    desc: bool,
    limit: i64,
    offset: i64,
    filters: Filters,
    download: bool,
    mimetypes: Vec<String>,
}

impl MessagesQuery {
    fn parse(q: &[(String, String)]) -> WahaResult<Self> {
        match first(q, "sortBy") {
            None | Some("" | "timestamp" | "messageTimestamp") => {}
            Some(_) => return Err(bad_values("sortBy", "timestamp, messageTimestamp")),
        }
        let desc = match first(q, "sortOrder") {
            None | Some("") | Some("desc") => true,
            Some("asc") => false,
            Some(_) => return Err(bad_values("sortOrder", "desc, asc")),
        };
        Ok(Self {
            desc,
            limit: parse_num("limit", first(q, "limit"))?.unwrap_or(10),
            offset: parse_num("offset", first(q, "offset"))?.unwrap_or(0),
            filters: Filters {
                gte: parse_num("filter.timestamp.gte", first(q, "filter.timestamp.gte"))?,
                lte: parse_num("filter.timestamp.lte", first(q, "filter.timestamp.lte"))?,
                from_me: parse_bool("filter.fromMe", first(q, "filter.fromMe"))?,
                ack: match first(q, "filter.ack").filter(|a| !a.is_empty()) {
                    None => None,
                    Some(a) => Some(ack_value(a).ok_or_else(|| bad_values("filter.ack", ACKS))?),
                },
            },
            download: parse_bool("downloadMedia", first(q, "downloadMedia"))?.unwrap_or(true),
            mimetypes: all(q, "downloadMediaMimetypes")
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
    }
}

async fn chat_messages(
    waha: &Waha,
    session: &Session,
    chat_id: &str,
    q: &MessagesQuery,
) -> WahaResult<Value> {
    let keys = store_keys(session, chat_id).await?;
    let f = &q.filters;
    let rows = if q.desc {
        stored_messages(session, &keys, f, q.offset, Some(q.limit)).await?
    } else {
        // Oldest first: the same window counted from the other end.
        let mut every = stored_messages(session, &keys, f, 0, None).await?;
        every.reverse();
        every
            .into_iter()
            .skip(q.offset.max(0) as usize)
            .take(q.limit.max(0) as usize)
            .collect()
    };
    let mimetypes: Vec<&str> = q.mimetypes.iter().map(String::as_str).collect();
    let mut out = Vec::with_capacity(rows.len());
    for m in &rows {
        out.push(wa_with_media(waha, session, m, q.download, &mimetypes).await);
    }
    Ok(Value::Array(out))
}

/// `GET /api/{session}/chats/{chatId}/messages`.
async fn messages(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let q = MessagesQuery::parse(&pairs(&raw))?;
    let session = waha.working(&name).await?;
    Ok(Json(chat_messages(&waha, &session, &chat_id, &q).await?))
}

/// Deprecated `GET /api/messages?chatId=&session=`.
async fn deprecated_messages(State(waha): St, RawQuery(raw): RawQuery) -> WahaResult<Json<Value>> {
    let raw = pairs(&raw);
    let q = MessagesQuery::parse(&raw)?;
    let chat_id = first(&raw, "chatId").unwrap_or_default().to_owned();
    if chat_id.is_empty() {
        return Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": ["chatId should not be empty"], "error": "Bad Request"}),
        ));
    }
    let name = first(&raw, "session")
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_owned();
    let session = waha.working(&name).await?;
    Ok(Json(chat_messages(&waha, &session, &chat_id, &q).await?))
}

/// `GET /api/{session}/chats/{chatId}/messages/{messageId}`.
async fn one_message(
    State(waha): St,
    Path((name, chat_id, message_id)): Path<(String, String, String)>,
    RawQuery(raw): RawQuery,
) -> WahaResult<Json<Value>> {
    let q = pairs(&raw);
    let download = parse_bool("downloadMedia", first(&q, "downloadMedia"))?.unwrap_or(true);
    let mimetypes = all(&q, "downloadMediaMimetypes");
    let key = ids::parse_message_id(&message_id, true).map_err(WahaError::bad_request)?;
    let session = waha.working(&name).await?;
    let keys = store_keys(&session, &chat_id).await?;
    let mut found = None;
    for chat in &keys {
        found = session
            .device
            .chats()
            .get_message_in_chat(&session.device.storage_partition(), chat, &key.id)
            .await
            .map_err(WahaError::internal)?;
        if found.is_some() {
            break;
        }
    }
    let m = found.ok_or_else(|| WahaError::not_found("Message not found"))?;
    Ok(Json(
        wa_with_media(&waha, &session, &m, download, &mimetypes).await,
    ))
}

/// `POST /api/{session}/chats/{chatId}/messages/read`: unread incoming
/// messages of the last `days` (latest `messages` of them).
async fn read(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let q = pairs(&raw);
    let count = parse_num("messages", first(&q, "messages"))?;
    let days = parse_num("days", first(&q, "days"))?.unwrap_or(7);
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let chat_raw = ids::to_jid(&chat_id);
    let is_group = ids::has_participant(&chat_raw);
    let limit = count.unwrap_or(if is_group { 100 } else { 30 });
    let f = Filters {
        gte: Some(crate::device::now() - days * 24 * 3600),
        from_me: Some(false),
        ..Default::default()
    };
    let keys = store_keys(&session, &chat_id).await?;
    let rows = stored_messages(&session, &keys, &f, 0, Some(limit)).await?;
    if rows.is_empty() {
        return Ok((StatusCode::CREATED, Json(json!({"ids": []}))));
    }
    let chat = parse_jid(&chat_raw).map_err(WahaError::bad_request)?;
    let mut batches: Vec<(Option<String>, Vec<&str>)> = Vec::new();
    for m in &rows {
        let sender = is_group.then(|| m.sender.clone());
        match batches.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, list)) => list.push(&m.id),
            None => batches.push((sender, vec![&m.id])),
        }
    }
    for (sender, list) in batches {
        let sender = sender.and_then(|s| parse_jid(&s).ok());
        client
            .mark_as_read(&chat, sender.as_ref(), &list)
            .await
            .map_err(WahaError::internal)?;
    }
    let read: Vec<Value> = rows.iter().map(|m| wa(&session, m)["id"].clone()).collect();
    Ok((StatusCode::CREATED, Json(json!({"ids": read}))))
}

/// `DELETE .../messages/{messageId}`: revoke for everyone.
async fn delete_message(
    State(waha): St,
    Path((name, chat_id, message_id)): Path<(String, String, String)>,
) -> WahaResult<Json<Value>> {
    let key = ids::parse_message_id(&message_id, false).map_err(WahaError::bad_request)?;
    let session = waha.working(&name).await?;
    let res = revoke(
        &session.device,
        &key.id,
        PhoneRequest {
            phone: ids::to_jid(&chat_id),
        },
        false,
    )
    .await?;
    Ok(Json(sent_json(&session, &chat_id, &res.message_id)))
}

fn sent_json(session: &Session, chat_id: &str, message_id: &str) -> Value {
    let chat = ids::to_jid(chat_id);
    let me = session.device.jid().unwrap_or_default();
    json!({
        "id": ids::build_message_id(&chat, message_id, true, ids::has_participant(&chat), &me),
        "_data": {"ID": message_id, "Chat": chat, "IsFromMe": true},
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EditBody {
    text: Option<String>,
}

/// `PUT .../messages/{messageId}`: edit the text of our message.
async fn edit_message(
    State(waha): St,
    Path((name, chat_id, message_id)): Path<(String, String, String)>,
    Body(body): Body<EditBody>,
) -> WahaResult<Json<Value>> {
    let text = body.text.filter(|t| !t.is_empty()).ok_or_else(|| {
        WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": ["text should not be empty"], "error": "Bad Request"}),
        )
    })?;
    let key = ids::parse_message_id(&message_id, true).map_err(WahaError::bad_request)?;
    let session = waha.working(&name).await?;
    let res = update(
        &session.device,
        &key.id,
        UpdateRequest {
            phone: ids::to_jid(&chat_id),
            message: text,
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(Json(sent_json(&session, &chat_id, &res.message_id)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PinBody {
    duration: Option<f64>,
}

/// `POST .../pin` (GOWS answers 501; ruwa pins through the message API).
async fn pin(
    State(waha): St,
    Path((name, chat_id, message_id)): Path<(String, String, String)>,
    Body(body): Body<PinBody>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let duration = body.duration.ok_or_else(|| {
        WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": ["duration should not be empty"], "error": "Bad Request"}),
        )
    })?;
    let key = ids::parse_message_id(&message_id, true).map_err(WahaError::bad_request)?;
    let session = waha.working(&name).await?;
    pin_message(
        &session.device,
        &key.id,
        PinMessageRequest {
            phone: ids::to_jid(&chat_id),
            duration: Some(duration as u32),
        },
        false,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"success": true}))))
}

async fn unpin(
    State(waha): St,
    Path((name, chat_id, message_id)): Path<(String, String, String)>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let key = ids::parse_message_id(&message_id, true).map_err(WahaError::bad_request)?;
    let session = waha.working(&name).await?;
    unpin_message(
        &session.device,
        &key.id,
        PhoneRequest {
            phone: ids::to_jid(&chat_id),
        },
        false,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"success": true}))))
}

async fn set_archived(
    waha: &Waha,
    name: &str,
    chat_id: &str,
    archived: bool,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let session = waha.working(name).await?;
    archive(
        &session.device,
        &ids::to_jid(chat_id),
        ArchiveRequest { archived },
        false,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"success": true}))))
}

/// `POST .../archive` (GOWS answers 501; ruwa archives through app state).
async fn archive_chat(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    set_archived(&waha, &name, &chat_id, true).await
}

async fn unarchive_chat(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    set_archived(&waha, &name, &chat_id, false).await
}

/// `POST .../unread` → `{success: true}` (GOWS).
async fn unread(
    State(waha): St,
    Path((name, chat_id)): Path<(String, String)>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    let session = waha.working(&name).await?;
    mark_read(
        &session.device,
        &ids::to_jid(&chat_id),
        MarkReadRequest { read: false },
        false,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"success": true}))))
}
