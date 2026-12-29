//! `/newsletter/*` (GOWA `usecase/newsletter.go`, `validations/newsletter_validation.go`).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{send::must_login, user::newsletter_value};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    wa::{
        Jid,
        channel_query::{self, Counters, DirectoryQuery},
        jid, message as msgx,
        sdk::{NewsletterError, NewsletterMessage, download::DownloadLimits},
    },
};

const SUFFIX: &str = "@newsletter";
/// GOWA `defaultPageSize`.
const DEFAULT_PAGE_SIZE: i64 = 25;
const INVITE_PREFIX: &str = "https://whatsapp.com/channel/";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct IdRequest {
    pub newsletter_id: String,
}

/// ozzo `Required` + `validateNewsletterJIDShape` on `newsletter_id`.
fn id_errors(id: &str, shape: bool) -> BTreeMap<&'static str, String> {
    let mut errors = BTreeMap::new();
    if id.is_empty() {
        errors.insert("newsletter_id", "cannot be blank".to_owned());
    } else if shape && let Some(error) = shape_error(id) {
        errors.insert("newsletter_id", error);
    }
    errors
}

/// GOWA `validateNewsletterJIDShape`.
fn shape_error(id: &str) -> Option<String> {
    let Some(local) = id.strip_suffix(SUFFIX) else {
        return Some(format!("must end with {SUFFIX}"));
    };
    let odd = |c: char| "@.:+".contains(c) || c.is_whitespace();
    (local.is_empty() || local.contains(odd)).then(|| "must be a valid newsletter JID".to_owned())
}

/// `ValidateJidWithLogin` for a newsletter id: login first, then parse.
fn target(
    device: &DeviceInstance,
    id: &str,
) -> ApiResult<(std::sync::Arc<crate::wa::sdk::prelude::Client>, Jid)> {
    let client = must_login(device)?;
    let jid = jid::parse_jid(id).map_err(ApiError::invalid_jid)?;
    Ok((client, jid))
}

fn failed(error: NewsletterError) -> ApiError {
    ApiError::internal(error)
}

/// `POST /newsletter/follow`.
pub async fn follow(device: &DeviceInstance, req: IdRequest) -> ApiResult<()> {
    super::chat::ozzo(id_errors(&req.newsletter_id, true))?;
    let (client, jid) = target(device, &req.newsletter_id)?;
    client.newsletter().join(&jid).await.map_err(failed)?;
    Ok(())
}

/// `POST /newsletter/unfollow` (GOWA checks presence only, not the shape).
pub async fn unfollow(device: &DeviceInstance, req: IdRequest) -> ApiResult<()> {
    super::chat::ozzo(id_errors(&req.newsletter_id, false))?;
    let (client, jid) = target(device, &req.newsletter_id)?;
    client.newsletter().leave(&jid).await.map_err(failed)?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CreateRequest {
    pub name: String,
    pub description: String,
}

/// `POST /newsletter/create` (GOWA v10.6.0): a channel owned by this account.
pub async fn create(device: &DeviceInstance, req: CreateRequest) -> ApiResult<Value> {
    let (name, description) = (req.name.trim(), req.description.trim());
    let mut errors = BTreeMap::new();
    if name.is_empty() {
        errors.insert("name", "cannot be blank".to_owned());
    }
    super::chat::ozzo(errors)?;
    let client = must_login(device)?;
    let metadata = client
        .newsletter()
        .create(name, (!description.is_empty()).then_some(description))
        .await
        .map_err(failed)?;
    Ok(newsletter_value(&metadata))
}

/// `POST /newsletter/mute` / `unmute` (GOWA v10.6.0): the channel's own
/// updates, the "Mute" a follower toggles.
pub async fn set_mute(device: &DeviceInstance, req: IdRequest, mute: bool) -> ApiResult<()> {
    super::chat::ozzo(id_errors(&req.newsletter_id, true))?;
    let (client, jid) = target(device, &req.newsletter_id)?;
    client
        .newsletter()
        .set_admin_mute(&jid, mute)
        .await
        .map_err(failed)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct InfoQuery {
    pub newsletter_id: String,
    pub invite: String,
}

/// `GET /newsletter/info`: exactly one of `newsletter_id` / `invite`.
pub async fn info(device: &DeviceInstance, q: InfoQuery) -> ApiResult<Value> {
    let (id, invite) = (q.newsletter_id.trim(), q.invite.trim());
    if id.is_empty() == invite.is_empty() {
        return Err(ApiError::validation(
            "exactly one of newsletter_id or invite must be provided.",
        ));
    }
    let mut errors = BTreeMap::new();
    if !q.newsletter_id.is_empty()
        && let Some(error) = shape_error(&q.newsletter_id)
    {
        errors.insert("newsletter_id", error);
    }
    super::chat::ozzo(errors)?;
    let metadata = if !invite.is_empty() {
        let client = must_login(device)?;
        let code = invite.strip_prefix(INVITE_PREFIX).unwrap_or(invite);
        client
            .newsletter()
            .get_metadata_by_invite(code)
            .await
            .map_err(failed)?
    } else {
        let (client, jid) = target(device, &q.newsletter_id)?;
        match client.newsletter().get_metadata(&jid).await {
            Err(e) if channel_query::refused(&e) => {
                let found = channel_query::info_as_guest(&client, &jid)
                    .await
                    .map_err(ApiError::internal)?
                    .ok_or_else(|| ApiError::internal("newsletter not found"))?;
                return Ok(channel_value(&found));
            }
            found => found.map_err(failed)?,
        }
    };
    Ok(newsletter_value(&metadata))
}

/// GOWA `queryInt`: 0 when omitted, 400 when present but not an integer.
fn query_int(field: &str, raw: Option<&str>) -> ApiResult<i64> {
    raw.map_or(Ok(0), str::parse)
        .map_err(|_| ApiError::validation(format!("{field}: must be an integer.")))
}

/// GOWA `pageQueryInt`: an explicit 0 is not a page size; omitted means 25.
fn page_size(field: &str, raw: Option<&str>) -> ApiResult<i64> {
    match (raw, query_int(field, raw)?) {
        (None, _) => Ok(DEFAULT_PAGE_SIZE),
        (_, 0) => Err(ApiError::validation(format!(
            "{field}: must be no less than 1."
        ))),
        (_, n) => Ok(n),
    }
}

fn check_range(
    errors: &mut BTreeMap<&'static str, String>,
    field: &'static str,
    value: i64,
    min: i64,
    max: i64,
) {
    if value < min {
        errors.insert(field, format!("must be no less than {min}"));
    } else if value > max {
        errors.insert(field, format!("must be no greater than {max}"));
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MessagesQuery {
    pub newsletter_id: String,
    pub count: Option<String>,
    pub before: Option<String>,
}

/// Counters of a full message, as `/newsletter/message-updates` reports them.
fn message_counters(m: &NewsletterMessage) -> Counters {
    Counters {
        server_id: m.server_id,
        message_id: m
            .message_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        kind: m.message_type_raw.clone().unwrap_or_default(),
        timestamp: m.timestamp as i64,
        views: m.views_count.unwrap_or(0),
        forwards: m.forwards_count.unwrap_or(0),
        reactions: m
            .reactions
            .iter()
            .map(|r| (r.code.clone(), r.count))
            .collect(),
    }
}

/// One message as GOWA's `domainNewsletter.Message`.
fn message_value(m: &Counters, text: &str) -> Value {
    let mut v = serde_json::Map::new();
    v.insert("server_id".into(), json!(m.server_id));
    if !m.message_id.is_empty() {
        v.insert("message_id".into(), m.message_id.clone().into());
    }
    if !m.kind.is_empty() {
        v.insert("type".into(), m.kind.clone().into());
    }
    if m.timestamp > 0 {
        let timestamp = super::chat::format_ts(m.timestamp);
        v.insert("timestamp".into(), timestamp.into());
    }
    v.insert("views_count".into(), json!(m.views));
    v.insert("forwards_count".into(), json!(m.forwards));
    if !m.reactions.is_empty() {
        let counts: serde_json::Map<String, Value> = m
            .reactions
            .iter()
            .map(|(code, count)| (code.clone(), json!(count)))
            .collect();
        v.insert("reaction_counts".into(), Value::Object(counts));
    }
    if !text.is_empty() {
        v.insert("text".into(), text.into());
    }
    Value::Object(v)
}

/// Which way a page walks, with the exclusive bound the caller gave (0 = none).
#[derive(Debug, Clone, Copy)]
enum Walk {
    Before(u64),
    After(u64),
}

/// GOWA `newsletterMessagePage`: a nonempty page names its continuation, and a
/// page that would make a caller loop or skip messages is an error.
fn message_page(rows: &[(Counters, String)], count: i64, walk: Walk) -> ApiResult<Value> {
    if rows.len() as i64 > count {
        return Err(ApiError::internal(format!(
            "newsletter response exceeds requested count {count}"
        )));
    }
    let mut ids = BTreeSet::new();
    for (row, _) in rows {
        let id = row.server_id;
        if id == 0 {
            return Err(ApiError::internal(
                "newsletter response contains a message without a positive server_id",
            ));
        }
        let outside = match walk {
            Walk::Before(before) => before > 0 && id >= before,
            Walk::After(after) => id <= after,
        };
        if outside {
            return Err(ApiError::internal(format!(
                "newsletter server_id {id} falls outside the requested page"
            )));
        }
        if !ids.insert(id) {
            return Err(ApiError::internal(format!(
                "duplicate newsletter server_id {id}"
            )));
        }
    }
    let data: Vec<Value> = rows
        .iter()
        .map(|(m, text)| message_value(m, text))
        .collect();
    let mut page = json!({ "data": data });
    let (key, next) = match walk {
        Walk::Before(_) => ("next_before", ids.first()),
        Walk::After(_) => ("next_after", ids.last()),
    };
    if let Some(next) = next {
        page[key] = json!(next);
    }
    Ok(page)
}

/// `GET /newsletter/messages`.
pub async fn messages(device: &DeviceInstance, q: MessagesQuery) -> ApiResult<Value> {
    let count = page_size("count", q.count.as_deref())?;
    let before = query_int("before", q.before.as_deref())?;
    let mut errors = id_errors(&q.newsletter_id, true);
    check_range(&mut errors, "count", count, 1, 100);
    check_range(&mut errors, "before", before, 0, i64::MAX);
    super::chat::ozzo(errors)?;
    let (client, jid) = target(device, &q.newsletter_id)?;
    let before = before as u64;
    let found = client
        .newsletter()
        .get_messages(jid, count as u32, (before != 0).then_some(before))
        .await
        .map_err(failed)?;
    let rows: Vec<_> = found
        .iter()
        .map(|m| {
            let text = m.message.as_ref().map(msgx::storage_text);
            (message_counters(m), text.unwrap_or_default())
        })
        .collect();
    message_page(&rows, count, Walk::Before(before))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MessageUpdatesQuery {
    pub newsletter_id: String,
    pub count: Option<String>,
    pub after: Option<String>,
    pub since: Option<String>,
}

/// `GET /newsletter/message-updates`: counters only, without the content.
pub async fn message_updates(device: &DeviceInstance, q: MessageUpdatesQuery) -> ApiResult<Value> {
    let count = page_size("count", q.count.as_deref())?;
    let after = query_int("after", q.after.as_deref())?;
    let since = query_int("since", q.since.as_deref())?;
    let mut errors = id_errors(&q.newsletter_id, true);
    check_range(&mut errors, "count", count, 1, 100);
    check_range(&mut errors, "since", since, 0, i64::MAX);
    check_range(&mut errors, "after", after, 1, i64::MAX);
    if after == 0 {
        errors.insert(
            "after",
            "must be a message server ID; WhatsApp does not answer message_updates without it"
                .into(),
        );
    }
    super::chat::ozzo(errors)?;
    let (client, jid) = target(device, &q.newsletter_id)?;
    let after = after as u64;
    let since = (since > 0).then_some(since);
    let found = channel_query::message_updates(&client, &jid, count as u32, after, since)
        .await
        .map_err(ApiError::internal)?;
    let rows: Vec<_> = found.into_iter().map(|m| (m, String::new())).collect();
    message_page(&rows, count, Walk::After(after))
}

const DIRECTORY_VIEWS: [&str; 5] = ["RECOMMENDED", "TRENDING", "POPULAR", "NEW", "FEATURED"];
const DIRECTORY_CATEGORIES: [&str; 7] = [
    "BUSINESS",
    "ENTERTAINMENT",
    "LIFESTYLE",
    "NEWS",
    "ORGANIZATIONS",
    "PEOPLE",
    "SPORTS",
];

/// ozzo `Each`: one message per bad entry, by position.
fn each_error(values: &[String], check: impl Fn(&str) -> bool, message: &str) -> Option<String> {
    let bad: BTreeMap<String, &str> = values
        .iter()
        .enumerate()
        .filter(|(_, v)| !check(v))
        .map(|(i, _)| (i.to_string(), message))
        .collect();
    let joined: Vec<String> = bad.iter().map(|(i, m)| format!("{i}: {m}")).collect();
    (!bad.is_empty()).then(|| format!("({}.)", joined.join("; ")))
}

/// Reads `/newsletter/directory` query pairs (GOWA `ValidateNewsletterDirectory`).
/// Lists may be repeated or comma separated.
fn directory_query(pairs: &[(String, String)]) -> ApiResult<DirectoryQuery> {
    let first = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let list = |key: &str| -> Vec<String> {
        pairs
            .iter()
            .filter(|(k, _)| k == key)
            .flat_map(|(_, v)| v.split(','))
            .map(|v| v.trim().to_uppercase())
            .filter(|v| !v.is_empty())
            .collect()
    };
    let raw_limit = first("limit");
    if raw_limit.is_some_and(|v| !v.is_empty() && v.parse::<i64>().is_err()) {
        // GOWA's struct binding refuses it before any field is checked.
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
            "Invalid request query",
        ));
    }
    let view = first("view").unwrap_or_default().trim().to_uppercase();
    let query = DirectoryQuery {
        search: first("search_text").unwrap_or_default().trim().to_owned(),
        view: if view.is_empty() {
            DIRECTORY_VIEWS[0].to_owned()
        } else {
            view
        },
        countries: list("country_codes"),
        categories: list("categories"),
        limit: page_size("limit", raw_limit)?,
        cursor: first("cursor").unwrap_or_default().to_owned(),
    };

    let mut errors = BTreeMap::new();
    if !DIRECTORY_VIEWS.contains(&query.view.as_str()) {
        errors.insert("view", "must be a valid value".to_owned());
    }
    check_range(&mut errors, "limit", query.limit, 1, 50);
    if query.search.is_empty() && query.countries.is_empty() {
        errors.insert(
            "country_codes",
            "at least one country code is required to browse the directory".to_owned(),
        );
    } else if let Some(e) = each_error(
        &query.countries,
        |v| v.len() == 2,
        "the length must be exactly 2",
    ) {
        errors.insert("country_codes", e);
    }
    if let Some(e) = each_error(
        &query.categories,
        |v| DIRECTORY_CATEGORIES.contains(&v),
        "must be a valid value",
    ) {
        errors.insert("categories", e);
    }
    super::chat::ozzo(errors)?;
    Ok(query)
}

/// One channel as GOWA's `domainNewsletter.Metadata`, from the raw GraphQL
/// value: unlike the SDK's `NewsletterMetadata` it has every field.
fn channel_value(raw: &Value) -> Value {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let lower = |v: &Value| text(v).to_lowercase();
    // WhatsApp sends numbers as strings; a missing one is "0" in GOWA.
    let number = |v: &Value| match v {
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => "0".to_owned(),
    };
    let label = |v: &Value| {
        json!({
            "text": text(&v["text"]),
            "id": text(&v["id"]),
            "update_time": number(&v["update_time"]),
        })
    };
    let picture = |v: &Value| {
        json!({
            "url": text(&v["url"]),
            "id": text(&v["id"]),
            "type": text(&v["type"]),
            "direct_path": text(&v["direct_path"]),
            "hash": v["hash"].as_str(),
        })
    };
    let thread = &raw["thread_metadata"];
    let viewer = &raw["viewer_metadata"];
    json!({
        "id": text(&raw["id"]),
        "state": {"type": lower(&raw["state"]["type"])},
        "thread_metadata": {
            "creation_time": number(&thread["creation_time"]),
            "invite": text(&thread["invite"]),
            "name": label(&thread["name"]),
            "description": label(&thread["description"]),
            "subscribers_count": number(&thread["subscribers_count"]),
            "verification": lower(&thread["verification"]),
            "picture": thread["picture"].is_object().then(|| picture(&thread["picture"])),
            "preview": picture(&thread["preview"]),
            "settings": {
                "reaction_codes": {"value": text(&thread["settings"]["reaction_codes"]["value"])},
            },
        },
        "viewer_metadata": viewer.is_object().then(|| json!({
            "mute": lower(&viewer["mute"]),
            "role": lower(&viewer["role"]),
        })),
    })
}

/// GOWA `parseNewsletterDirectory`: exactly one page, whatever its field name.
fn directory_page(data: &Value, cursor: &str) -> ApiResult<Value> {
    let pages = data.as_object().map(|o| o.len()).unwrap_or(0);
    let Some(page) = data
        .as_object()
        .and_then(|o| o.values().next())
        .filter(|_| pages == 1)
    else {
        return Err(ApiError::internal(format!(
            "expected one newsletter directory page, got {pages}"
        )));
    };
    let info = &page["page_info"];
    let (Some(result), Some(has_more)) = (page["result"].as_array(), info["hasNextPage"].as_bool())
    else {
        return Err(ApiError::internal(
            "newsletter directory page is missing result or hasNextPage",
        ));
    };
    let mut out = json!({
        "data": result.iter().map(channel_value).collect::<Vec<_>>(),
        "has_more": has_more,
    });
    if has_more {
        let next = info["endCursor"].as_str().unwrap_or_default();
        if next.is_empty() || next == cursor {
            return Err(ApiError::internal(
                "newsletter directory did not return an advancing cursor",
            ));
        }
        out["next_cursor"] = next.into();
    }
    Ok(out)
}

/// `GET /newsletter/directory`: browse or search the public channels.
pub async fn directory(device: &DeviceInstance, pairs: &[(String, String)]) -> ApiResult<Value> {
    let query = directory_query(pairs)?;
    let client = must_login(device)?;
    let data = channel_query::directory(&client, &query)
        .await
        .map_err(|e| ApiError::internal(format!("failed to query newsletter directory: {e}")))?;
    directory_page(&data, &query.cursor)
}

#[derive(Debug, Default, Serialize)]
pub struct MediaDownload {
    pub server_id: i64,
    pub message_id: String,
    pub status: String,
    pub media_type: String,
    pub mime_type: String,
    pub filename: String,
    pub file_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file_url: String,
    pub file_size: i64,
}

/// `GET /newsletter/messages/{server_id}/download`: fetch the one message,
/// save its media under `<media_dir>/<channel id>/<YYYY-MM-DD>/`.
pub async fn download_media(
    device: &DeviceInstance,
    raw_server_id: &str,
    newsletter_id: &str,
    media_dir: &Path,
) -> ApiResult<MediaDownload> {
    let server_id: i64 = raw_server_id
        .parse()
        .map_err(|_| ApiError::validation("server_id: must be a valid integer."))?;
    let mut errors = id_errors(newsletter_id, true);
    if server_id < 1 {
        errors.insert("server_id", "must be no less than 1".into());
    }
    super::chat::ozzo(errors)?;
    let (client, jid) = target(device, newsletter_id)?;
    let found = client
        .newsletter()
        .get_messages(jid.clone(), 1, Some(server_id as u64 + 1))
        .await
        .map_err(|e| ApiError::internal(format!("failed to get newsletter message: {e}")))?;
    let message = found
        .iter()
        .find(|m| m.server_id == server_id as u64)
        .ok_or_else(|| {
            ApiError::internal(format!(
                "newsletter message with server ID {server_id} not found"
            ))
        })?;
    let not_media = || {
        ApiError::internal(format!(
            "newsletter message {server_id} does not contain downloadable media"
        ))
    };
    let msg = message.message.as_ref().ok_or_else(not_media)?;
    let (source, media_type, mime, filename): (
        &dyn crate::wa::sdk::download::Downloadable,
        _,
        _,
        _,
    ) = if let Some(x) = msg.image_message.as_option() {
        (x, "image", x.mimetype.clone(), "")
    } else if let Some(x) = msg.video_message.as_option() {
        (x, "video", x.mimetype.clone(), "")
    } else if let Some(x) = msg.ptv_message.as_option() {
        (x, "video_note", x.mimetype.clone(), "")
    } else if let Some(x) = msg.audio_message.as_option() {
        (x, "audio", x.mimetype.clone(), "")
    } else if let Some(x) = msg.document_message.as_option() {
        (
            x,
            "document",
            x.mimetype.clone(),
            x.file_name.as_deref().unwrap_or(""),
        )
    } else if let Some(x) = msg.sticker_message.as_option() {
        (x, "sticker", x.mimetype.clone(), "")
    } else {
        return Err(not_media());
    };

    let channel_dir: String = jid.user.chars().filter(char::is_ascii_digit).collect();
    let day = chrono::DateTime::from_timestamp(message.timestamp as i64, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string();
    let dir = media_dir.join(channel_dir).join(day);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| ApiError::internal(format!("failed to create media directory: {e}")))?;
    let bytes = client
        .download(source, DownloadLimits::default())
        .await
        .map_err(|e| ApiError::internal(format!("failed to download newsletter media: {e}")))?;
    let mime = mime.unwrap_or_default();
    let name = format!(
        "{}-{}{}",
        crate::device::now(),
        uuid::Uuid::new_v4(),
        crate::media::extension_for(filename, &mime)
    );
    let path = dir.join(&name);
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| ApiError::internal(format!("failed to download newsletter media: {e}")))?;
    let file_path = path.to_string_lossy().into_owned();
    Ok(MediaDownload {
        server_id,
        message_id: message
            .message_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        status: format!("Media downloaded successfully to {file_path}"),
        media_type: media_type.into(),
        mime_type: mime,
        filename: name,
        file_path,
        file_url: String::new(),
        file_size: bytes.len() as i64,
    })
}

fn status_value(s: &crate::device::live_updates::Status) -> Value {
    let mut v = json!({
        "newsletter_id": s.newsletter,
        "duration_seconds": s.duration_secs,
        "expires_at": super::chat::format_ts(s.expires_at),
        "renewed_at": super::chat::format_ts(s.renewed_at),
    });
    if !s.last_error.is_empty() {
        v["last_error"] = s.last_error.clone().into();
    }
    v
}

/// `GET /newsletter/live-updates`: always an array, sorted by channel.
pub fn live_updates_list(device: &DeviceInstance) -> Value {
    json!({ "data": device.live_updates.list().iter().map(status_value).collect::<Vec<_>>() })
}

/// `POST /newsletter/live-updates`.
pub async fn live_updates_subscribe(
    device: &std::sync::Arc<DeviceInstance>,
    req: IdRequest,
) -> ApiResult<Value> {
    super::chat::ozzo(id_errors(&req.newsletter_id, true))?;
    let (_, jid) = target(device, &req.newsletter_id)?;
    let status = device
        .live_updates
        .subscribe(device, jid)
        .await
        .map_err(ApiError::internal)?;
    Ok(status_value(&status))
}

/// `DELETE /newsletter/live-updates?newsletter_id=…`.
pub fn live_updates_unsubscribe(device: &DeviceInstance, id: &str) -> ApiResult<()> {
    super::chat::ozzo(id_errors(id, true))?;
    let jid =
        jid::parse_jid(id).map_err(|_| ApiError::validation("newsletter_id: invalid JID."))?;
    if device.live_updates.unsubscribe(&jid) {
        Ok(())
    } else {
        Err(ApiError::validation(format!(
            "newsletter_id: no live updates subscription for {jid}."
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_validation_messages() {
        let msg = |e| super::super::chat::ozzo(e).unwrap_err().message;
        assert_eq!(msg(id_errors("", true)), "newsletter_id: cannot be blank.");
        assert_eq!(
            msg(id_errors("628@s.whatsapp.net", true)),
            "newsletter_id: must end with @newsletter."
        );
        for odd in ["@newsletter", "1:2@newsletter", "1 2@newsletter"] {
            assert_eq!(
                msg(id_errors(odd, true)),
                "newsletter_id: must be a valid newsletter JID."
            );
        }
        // Unfollow checks presence only.
        assert!(super::super::chat::ozzo(id_errors("628@s.whatsapp.net", false)).is_ok());
        assert!(super::super::chat::ozzo(id_errors("1@newsletter", true)).is_ok());
    }

    #[test]
    fn query_ints_like_gowa() {
        assert_eq!(query_int("after", None).unwrap(), 0);
        assert_eq!(query_int("after", Some("12")).unwrap(), 12);
        for bad in ["", "x", "0.5", "9223372036854775808"] {
            let e = query_int("since", Some(bad)).unwrap_err();
            assert_eq!(e.message, "since: must be an integer.", "{bad}");
        }
        assert_eq!(page_size("count", None).unwrap(), 25);
        assert_eq!(page_size("count", Some("3")).unwrap(), 3);
        let e = page_size("count", Some("0")).unwrap_err();
        assert_eq!(e.message, "count: must be no less than 1.");
    }

    fn row(server_id: u64) -> (Counters, String) {
        let counters = Counters {
            server_id,
            ..Default::default()
        };
        (counters, String::new())
    }

    #[test]
    fn message_pages_name_their_continuation() {
        let rows = [row(9), row(7), row(8)];
        let page = message_page(&rows, 3, Walk::Before(0)).unwrap();
        assert_eq!(page["next_before"], 7);
        assert!(page.get("next_after").is_none());
        let page = message_page(&rows, 3, Walk::After(6)).unwrap();
        assert_eq!(page["next_after"], 9);
        assert!(page.get("next_before").is_none());
        // An empty page ends the traversal.
        for walk in [Walk::Before(5), Walk::After(5)] {
            assert_eq!(message_page(&[], 3, walk).unwrap(), json!({"data": []}));
        }

        for (rows, count, walk, error) in [
            (vec![row(1), row(2)], 1, Walk::Before(0), "exceeds"),
            (vec![row(0)], 5, Walk::Before(0), "positive server_id"),
            (vec![row(5)], 5, Walk::Before(5), "falls outside"),
            (vec![row(5)], 5, Walk::After(5), "falls outside"),
            (vec![row(5), row(5)], 5, Walk::After(1), "duplicate"),
        ] {
            let e = message_page(&rows, count, walk).unwrap_err();
            assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert!(e.message.contains(error), "{}", e.message);
        }
    }

    #[test]
    fn message_rows_keep_zero_counters_and_drop_missing_fields() {
        let bare = message_value(&row(7).0, "");
        assert_eq!(
            bare,
            json!({"server_id": 7, "views_count": 0, "forwards_count": 0})
        );
        let full = Counters {
            server_id: 7,
            message_id: "3A74".into(),
            kind: "text".into(),
            timestamp: 1_700_000_000,
            views: 10,
            forwards: 3,
            reactions: vec![("👍".into(), 5)],
        };
        assert_eq!(
            message_value(&full, "hi"),
            json!({
                "server_id": 7,
                "message_id": "3A74",
                "type": "text",
                "timestamp": "2023-11-14T22:13:20Z",
                "views_count": 10,
                "forwards_count": 3,
                "reaction_counts": {"👍": 5},
                "text": "hi",
            })
        );
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn directory_query_normalises_lists() {
        let q = directory_query(&pairs(&[
            ("view", " popular "),
            ("country_codes", "id, br"),
            ("country_codes", "US"),
            ("categories", "news,,sports"),
            ("cursor", " A+/=%25 "),
        ]))
        .unwrap();
        assert_eq!(q.view, "POPULAR");
        assert_eq!(q.countries, ["ID", "BR", "US"]);
        assert_eq!(q.categories, ["NEWS", "SPORTS"]);
        assert_eq!(q.limit, 25);
        assert_eq!(q.cursor, " A+/=%25 ", "the cursor is opaque");

        // A search needs no country.
        let q = directory_query(&pairs(&[("search_text", " news "), ("limit", "50")])).unwrap();
        assert_eq!((q.search.as_str(), q.limit), ("news", 50));
    }

    #[test]
    fn directory_page_like_gowa() {
        let page = directory_page(
            &json!({"xwa2_newsletters_directory_list": {
                "page_info": {"hasNextPage": true, "endCursor": "next"},
                "result": [{
                    "id": "120363123456789@newsletter",
                    "state": {"type": "ACTIVE"},
                    "thread_metadata": {
                        "creation_time": "1688746895",
                        "invite": "0029Va",
                        "name": {"text": "News", "id": "1", "update_time": "1688746895480511"},
                        "subscribers_count": "1234",
                        "verification": "VERIFIED",
                        "preview": {"id": "2", "type": "PREVIEW", "direct_path": "/v/x.jpg"},
                    },
                }],
            }}),
            "",
        )
        .unwrap();
        assert_eq!(
            page,
            json!({
                "has_more": true,
                "next_cursor": "next",
                "data": [{
                    "id": "120363123456789@newsletter",
                    "state": {"type": "active"},
                    "thread_metadata": {
                        "creation_time": "1688746895",
                        "invite": "0029Va",
                        "name": {"text": "News", "id": "1", "update_time": "1688746895480511"},
                        "description": {"text": "", "id": "", "update_time": "0"},
                        "subscribers_count": "1234",
                        "verification": "verified",
                        "picture": null,
                        "preview": {
                            "url": "", "id": "2", "type": "PREVIEW",
                            "direct_path": "/v/x.jpg", "hash": null,
                        },
                        "settings": {"reaction_codes": {"value": ""}},
                    },
                    "viewer_metadata": null,
                }],
            })
        );

        let last = json!({"x": {"result": [], "page_info": {"hasNextPage": false}}});
        assert_eq!(
            directory_page(&last, "same").unwrap(),
            json!({"data": [], "has_more": false})
        );
    }

    #[test]
    fn directory_rejects_incomplete_pages() {
        let done = json!({"result": [], "page_info": {"hasNextPage": false}});
        for raw in [
            Value::Null,
            json!({}),
            json!({"first": done, "second": done}),
            json!({"x": {"page_info": {"hasNextPage": false}}}),
            json!({"x": {"result": [], "page_info": {}}}),
            json!({"x": {"result": [], "page_info": {"hasNextPage": true}}}),
            json!({"x": {"result": [], "page_info": {"hasNextPage": true, "endCursor": "same"}}}),
        ] {
            assert!(directory_page(&raw, "same").is_err(), "{raw}");
        }
    }
}
