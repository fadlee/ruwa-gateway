//! `📢 Channels` (`/api/{session}/channels*`), after WAHA
//! `channels.controller.ts` and GOWS. `DELETE` is 501 in GOWS but supported
//! here.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Body, St, chatting::FileInput, loose_json};
use crate::{
    events::IncomingMessage,
    media,
    usecase::send::must_login,
    wa::{
        Jid,
        channel_query::{self, DirectoryQuery},
        sdk::{Client, NewsletterMessage},
    },
    waha::{
        channels::{self, CATEGORIES, COUNTRIES, VIEWS},
        error::{WahaError, WahaResult},
        message::{self, Source},
        session::{Session, Waha},
    },
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/channels", get(list).post(create))
        .route("/api/{session}/channels/search/views", get(views))
        .route("/api/{session}/channels/search/countries", get(countries))
        .route("/api/{session}/channels/search/categories", get(categories))
        .route("/api/{session}/channels/search/by-view", post(by_view))
        .route("/api/{session}/channels/search/by-text", post(by_text))
        .route("/api/{session}/channels/{id}", get(info).delete(delete))
        .route(
            "/api/{session}/channels/{id}/messages/preview",
            get(preview),
        )
        .route("/api/{session}/channels/{id}/follow", post(follow))
        .route("/api/{session}/channels/{id}/unfollow", post(unfollow))
        .route("/api/{session}/channels/{id}/mute", post(mute))
        .route("/api/{session}/channels/{id}/unmute", post(unmute))
}

fn failed(e: impl ToString) -> WahaError {
    WahaError::internal(e)
}

fn newsletter_jid(id: &str) -> WahaResult<Jid> {
    id.parse::<Jid>()
        .ok()
        .filter(|j| id.ends_with("@newsletter") && !j.user.is_empty())
        .ok_or_else(|| WahaError::bad_request(format!("Invalid channel id: {id}")))
}

async fn client_of(waha: &Waha, name: &str) -> WahaResult<(Arc<Session>, Arc<Client>)> {
    let session = waha.working(name).await?;
    let client = must_login(&session.device)?;
    Ok((session, client))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ListQuery {
    role: Option<String>,
}

/// `GET /channels?role=`: followed and own channels.
async fn list(
    State(waha): St,
    Path(name): Path<String>,
    Query(q): Query<ListQuery>,
) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(&waha, &name).await?;
    let found = client
        .newsletter()
        .list_subscribed()
        .await
        .map_err(failed)?;
    let channels = found
        .iter()
        .map(channels::channel_json)
        .filter(|c| q.role.as_deref().is_none_or(|r| c["role"] == r))
        .collect();
    Ok(Json(Value::Array(channels)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CreateRequest {
    name: String,
    description: Option<String>,
    picture: Option<FileInput>,
}

/// `POST /channels` → 201 `Channel`.
async fn create(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<CreateRequest>,
) -> WahaResult<(StatusCode, Json<Value>)> {
    super::profile::require(&[("name", !req.name.is_empty())])?;
    let (_, client) = client_of(&waha, &name).await?;
    let picture = match req.picture {
        Some(file) => Some(file.load(media::MAX_IMAGE_SIZE).await?),
        None => None,
    };
    let api = client.newsletter();
    let mut created = api
        .create(&req.name, req.description.as_deref())
        .await
        .map_err(failed)?;
    if let Some(picture) = picture {
        created = api
            .set_picture(&created.jid, &picture.bytes)
            .await
            .map_err(failed)?;
    }
    Ok((StatusCode::CREATED, Json(channels::channel_json(&created))))
}

/// The channel for an id (`…@newsletter`) or an invite code / link.
async fn metadata(client: &Client, id: &str) -> WahaResult<crate::wa::sdk::NewsletterMetadata> {
    let api = client.newsletter();
    if id.ends_with("@newsletter") {
        let jid = newsletter_jid(id)?;
        match api.get_metadata(&jid).await {
            Err(e) if channel_query::refused(&e) => channel_query::info_as_guest(client, &jid)
                .await
                .map_err(failed)?
                .as_ref()
                .and_then(channel_query::public_metadata)
                .ok_or_else(|| failed("newsletter not found")),
            found => found.map_err(failed),
        }
    } else {
        api.get_metadata_by_invite(&channels::invite_code(id))
            .await
            .map_err(failed)
    }
}

async fn info(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(&waha, &name).await?;
    Ok(Json(channels::channel_json(&metadata(&client, &id).await?)))
}

async fn delete(State(waha): St, Path((name, id)): Path<(String, String)>) -> WahaResult<Response> {
    let jid = newsletter_jid(&id)?;
    let (_, client) = client_of(&waha, &name).await?;
    client.newsletter().delete(&jid).await.map_err(failed)?;
    Ok(StatusCode::OK.into_response())
}

/// `POST /channels/{id}/follow|unfollow|mute|unmute` → 201 `{}`.
async fn toggle(waha: &Waha, name: &str, id: &str, action: Action) -> WahaResult<Response> {
    let jid = newsletter_jid(id)?;
    let (_, client) = client_of(waha, name).await?;
    let api = client.newsletter();
    match action {
        Action::Follow => api.join(&jid).await.map(drop),
        Action::Unfollow => api.leave(&jid).await,
        Action::Mute => api.set_admin_mute(&jid, true).await,
        Action::Unmute => api.set_admin_mute(&jid, false).await,
    }
    .map_err(failed)?;
    Ok((StatusCode::CREATED, Json(json!({}))).into_response())
}

enum Action {
    Follow,
    Unfollow,
    Mute,
    Unmute,
}

async fn follow(State(waha): St, Path((n, id)): Path<(String, String)>) -> WahaResult<Response> {
    toggle(&waha, &n, &id, Action::Follow).await
}

async fn unfollow(State(waha): St, Path((n, id)): Path<(String, String)>) -> WahaResult<Response> {
    toggle(&waha, &n, &id, Action::Unfollow).await
}

async fn mute(State(waha): St, Path((n, id)): Path<(String, String)>) -> WahaResult<Response> {
    toggle(&waha, &n, &id, Action::Mute).await
}

async fn unmute(State(waha): St, Path((n, id)): Path<(String, String)>) -> WahaResult<Response> {
    toggle(&waha, &n, &id, Action::Unmute).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PreviewQuery {
    download_media: Option<String>,
    limit: Option<String>,
}

/// `PreviewChannelMessages` validation: `(downloadMedia, limit)`.
fn preview_query(q: &PreviewQuery) -> WahaResult<(bool, u32)> {
    let mut errors = Vec::new();
    let download = match q.download_media.as_deref() {
        None | Some("" | "false" | "0") => false,
        Some("true" | "1") => true,
        Some(_) => {
            errors.push("downloadMedia must be a boolean value");
            false
        }
    };
    let limit = match q.limit.as_deref() {
        None | Some("") => 10,
        Some(v) => match v.parse::<f64>() {
            Ok(n) if n.is_finite() => n.clamp(1.0, 100.0) as u32,
            _ => {
                errors.push("limit must be a number conforming to the specified constraints");
                10
            }
        },
    };
    if !errors.is_empty() {
        return Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": errors, "error": "Bad Request"}),
        ));
    }
    Ok((download, limit))
}

/// A channel post as the `WAMessage` GOWS builds for it (sender = channel).
fn post_message(channel: &Jid, m: &NewsletterMessage) -> Option<IncomingMessage> {
    Some(IncomingMessage {
        id: m
            .message_id
            .as_ref()
            .map_or_else(|| m.server_id.to_string(), ToString::to_string),
        chat: channel.clone(),
        sender: channel.clone(),
        is_from_me: false,
        push_name: String::new(),
        timestamp: m.timestamp as i64,
        verified_name: None,
        verified_level: None,
        is_business: false,
        sender_alt: None,
        admin_revoke: false,
        message: Arc::new(m.message.clone()?),
    })
}

/// `GET /channels/{id}/messages/preview` → `ChannelMessage[]`.
async fn preview(
    State(waha): St,
    Path((name, id)): Path<(String, String)>,
    Query(q): Query<PreviewQuery>,
) -> WahaResult<Json<Value>> {
    let (download, limit) = preview_query(&q)?;
    let (session, client) = client_of(&waha, &name).await?;
    let channel = metadata(&client, &id).await?;
    let posts = client
        .newsletter()
        .get_messages(channel.jid.clone(), limit, None)
        .await
        .map_err(failed)?;
    let mut out = Vec::new();
    for post in &posts {
        let Some(m) = post_message(&channel.jid, post) else {
            continue;
        };
        let mut wa = message::wa_message(&m, Source::App);
        if download
            && wa.get("hasMedia").and_then(Value::as_bool) == Some(true)
            && let Some(media) = message::download_media(
                &client,
                &m.message,
                wa.get("id").and_then(Value::as_str).unwrap_or_default(),
                &session.name,
                &waha.settings.files_dir,
                &waha.settings.base_url,
            )
            .await
        {
            wa.insert(
                "mediaUrl".into(),
                media.get("url").cloned().unwrap_or(Value::Null),
            );
            wa.insert("media".into(), media);
        }
        let reactions: Vec<(String, u64)> = post
            .reactions
            .iter()
            .map(|r| (r.code.clone(), r.count))
            .collect();
        out.push(json!({
            "message": Value::Object(wa),
            "reactions": channels::reactions_json(&reactions),
            "viewCount": post.views_count,
        }));
    }
    Ok(Json(Value::Array(out)))
}

/// Reads the fields of a `ChannelSearch*` body as class-validator does: every
/// problem is listed, and a field left out takes its default.
struct SearchBody<'a> {
    body: &'a Value,
    errors: Vec<String>,
}

impl SearchBody<'_> {
    fn string(&mut self, key: &str, default: &str) -> String {
        match self.body.get(key) {
            None => default.to_owned(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                self.errors.push(format!("{key} must be a string"));
                String::new()
            }
        }
    }

    fn strings(&mut self, key: &str, default: &[&str], required: bool) -> Vec<String> {
        let Some(value) = self.body.get(key) else {
            return default.iter().map(ToString::to_string).collect();
        };
        let items = value.as_array();
        if required && items.is_none_or(Vec::is_empty) {
            self.errors
                .push(format!("{key} must contain at least 1 elements"));
        }
        // A lone value is checked as if it were the only entry.
        let entries = items.map_or(std::slice::from_ref(value), Vec::as_slice);
        if !entries.iter().all(Value::is_string) {
            self.errors
                .push(format!("each value in {key} must be a string"));
        }
        if items.is_none() {
            self.errors.push(format!("{key} must be an array"));
        }
        entries
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    }

    /// The paging fields, which come last, and then the verdict.
    fn finish(mut self, mut query: DirectoryQuery) -> WahaResult<DirectoryQuery> {
        query.limit = match self.body.get("limit") {
            None | Some(Value::Null) => 50,
            Some(Value::Number(n)) => n.as_f64().unwrap_or_default() as i64,
            Some(_) => {
                self.errors
                    .push("limit must be a number conforming to the specified constraints".into());
                0
            }
        };
        query.cursor = self.string("startCursor", "");
        if self.errors.is_empty() {
            return Ok(query);
        }
        Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": self.errors, "error": "Bad Request"}),
        ))
    }
}

/// `ChannelSearchByView`.
fn view_query(body: &Value) -> WahaResult<DirectoryQuery> {
    let mut b = SearchBody {
        body,
        errors: Vec::new(),
    };
    let query = DirectoryQuery {
        view: b.string("view", "RECOMMENDED"),
        countries: b.strings("countries", &["US"], true),
        categories: b.strings("categories", &[], false),
        ..Default::default()
    };
    b.finish(query)
}

/// `ChannelSearchByText`.
fn text_query(body: &Value) -> WahaResult<DirectoryQuery> {
    let mut b = SearchBody {
        body,
        errors: Vec::new(),
    };
    if matches!(body.get("text"), Some(v) if v.is_null() || v == "") {
        b.errors.push("text should not be empty".into());
    }
    let query = DirectoryQuery {
        search: b.string("text", "Donald Trump"),
        categories: b.strings("categories", &[], false),
        ..Default::default()
    };
    b.finish(query)
}

/// `POST /channels/search/by-view|by-text` → 200 `ChannelListResult`.
async fn search(waha: &Waha, name: &str, query: DirectoryQuery) -> WahaResult<Json<Value>> {
    let (_, client) = client_of(waha, name).await?;
    let data = channel_query::directory(&client, &query)
        .await
        .map_err(failed)?;
    channels::list_result(&data)
        .map(Json)
        .ok_or_else(|| failed("unexpected channel directory response"))
}

async fn by_view(State(waha): St, Path(name): Path<String>, raw: Bytes) -> WahaResult<Json<Value>> {
    search(&waha, &name, view_query(&loose_json(&raw)?)?).await
}

async fn by_text(State(waha): St, Path(name): Path<String>, raw: Bytes) -> WahaResult<Json<Value>> {
    search(&waha, &name, text_query(&loose_json(&raw)?)?).await
}

fn pairs(list: &[(&str, &str)], key: &str) -> Json<Value> {
    Json(Value::Array(
        list.iter()
            .map(|(k, v)| json!({key: k, "name": v}))
            .collect(),
    ))
}

async fn views(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    waha.working(&name).await?;
    Ok(pairs(&VIEWS, "value"))
}

async fn countries(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    waha.working(&name).await?;
    Ok(pairs(&COUNTRIES, "code"))
}

async fn categories(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    waha.working(&name).await?;
    Ok(pairs(&CATEGORIES, "value"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_bodies_have_wahas_defaults() {
        let q = view_query(&json!({})).unwrap();
        assert_eq!(
            (q.view.as_str(), q.limit, q.cursor.as_str()),
            ("RECOMMENDED", 50, "")
        );
        assert_eq!((q.countries, q.categories), (vec!["US".into()], vec![]));
        assert_eq!(q.search, "");
        let q = text_query(&json!({})).unwrap();
        assert_eq!((q.search.as_str(), q.limit), ("Donald Trump", 50));

        let q = view_query(&json!({
            "view": "NEW", "countries": ["ID", "BR"], "categories": ["NEWS"],
            "limit": 5, "startCursor": "abc",
        }))
        .unwrap();
        assert_eq!(
            (q.view.as_str(), q.limit, q.cursor.as_str()),
            ("NEW", 5, "abc")
        );
        assert_eq!(q.countries, ["ID", "BR"]);
        assert_eq!(q.categories, ["NEWS"]);
    }

    #[test]
    fn preview_query_validation() {
        let q = PreviewQuery::default();
        assert_eq!(preview_query(&q).unwrap(), (false, 10));
        let q = PreviewQuery {
            download_media: Some("true".into()),
            limit: Some("500".into()),
        };
        assert_eq!(preview_query(&q).unwrap(), (true, 100));
        let q = PreviewQuery {
            download_media: Some("x".into()),
            limit: Some("y".into()),
        };
        assert_eq!(
            preview_query(&q).unwrap_err().body["message"],
            json!([
                "downloadMedia must be a boolean value",
                "limit must be a number conforming to the specified constraints"
            ])
        );
    }
}
