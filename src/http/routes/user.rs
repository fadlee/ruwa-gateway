//! `/user/*` endpoints (GOWA `ui/rest/user.go`). Fase 2: check and info.

use std::collections::HashMap;

use axum::{
    Extension, Router,
    extract::Query,
    response::Response,
    routing::{get, post},
};
use serde::Deserialize;

use crate::{
    error::ApiResult,
    http::{
        AppState,
        device_scope::Device,
        extract::{Body, Payload},
        pagination, response,
    },
    usecase::{group, user},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/user/check", get(check))
        .route("/user/info", get(info))
        .route("/user/my/groups", get(my_groups))
        .route("/user/my/newsletters", get(my_newsletters))
        .route("/user/business-profile", get(business_profile))
        .route("/user/my/privacy", get(my_privacy).post(change_privacy))
        .route("/user/lid", get(user_lid))
        .route("/user/my/contacts", get(my_contacts))
        .route("/user/my/contacts/detailed", get(my_contacts_detailed))
        .route("/user/my/blocklist", get(my_blocklist))
        .route("/user/block", post(block))
        .route("/user/unblock", post(unblock))
        .route("/user/pushname", post(push_name))
        .route("/user/presence/subscribe", post(subscribe))
        .route(
            "/user/avatar",
            get(avatar).post(change_avatar).delete(remove_avatar),
        )
        .route("/user/about", post(change_about))
}

#[derive(Deserialize)]
struct PhoneQuery {
    #[serde(default)]
    phone: String,
}

async fn check(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<PhoneQuery>,
) -> ApiResult<Response> {
    let res = user::check(&device, &q.phone).await?;
    Ok(response::success("Success check user", res))
}

async fn info(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<PhoneQuery>,
) -> ApiResult<Response> {
    let res = user::info(&device, &q.phone).await?;
    Ok(response::success("Success get user info", res))
}

async fn my_groups(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let participants = match q.get("participants") {
        None => false,
        Some(raw) => go_parse_bool(raw).ok_or_else(|| {
            crate::error::ApiError::validation("participants: must be a boolean.")
        })?,
    };
    let req = group::MyGroupsRequest {
        search: q.get("search").cloned().unwrap_or_default(),
        participants,
        limit,
        offset,
    };
    let res = group::my_groups(&device, req).await?;
    Ok(response::success("Success get list groups", res))
}

/// Go `strconv.ParseBool`.
fn go_parse_bool(raw: &str) -> Option<bool> {
    match raw {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

async fn my_privacy(Extension(Device(device)): Extension<Device>) -> ApiResult<Response> {
    let res = user::my_privacy(&device).await?;
    Ok(response::success("Success get privacy", res))
}

async fn change_privacy(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::ChangePrivacyRequest>,
) -> ApiResult<Response> {
    let res = user::change_privacy(&device, req).await?;
    Ok(response::success("Success update privacy", res))
}

async fn user_lid(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<PhoneQuery>,
) -> ApiResult<Response> {
    let res = user::user_lid(&device, &q.phone).await?;
    Ok(response::success("Success get LID", res))
}

async fn my_contacts(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let res = user::my_contacts(&device).await?;
    Ok(response::success(
        "Success get list contacts",
        pagination::paginate_value(res, limit, offset),
    ))
}

async fn my_contacts_detailed(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let res = user::my_contacts_detailed(&device).await?;
    Ok(response::success(
        "Success get detailed contacts",
        pagination::paginate_value(res, limit, offset),
    ))
}

async fn my_blocklist(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let res = user::my_blocklist(&device).await?;
    Ok(response::success(
        "Success get blocklist",
        pagination::paginate(res, limit, offset),
    ))
}

async fn block(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::BlockRequest>,
) -> ApiResult<Response> {
    let res = user::block(&device, req).await?;
    Ok(response::success("Success block user", res))
}

async fn unblock(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::BlockRequest>,
) -> ApiResult<Response> {
    let res = user::unblock(&device, req).await?;
    Ok(response::success("Success unblock user", res))
}

async fn push_name(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::PushNameRequest>,
) -> ApiResult<Response> {
    user::change_push_name(&device, req).await?;
    Ok(response::success(
        "Success change push name",
        serde_json::Value::Null,
    ))
}

async fn subscribe(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::SubscribeRequest>,
) -> ApiResult<Response> {
    let res = user::subscribe_presence(&device, req).await?;
    Ok(response::success("Success subscribe to user presence", res))
}

async fn avatar(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<user::AvatarQuery>,
) -> ApiResult<Response> {
    let res = user::avatar(&device, q).await?;
    Ok(response::success("Success get avatar", res))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AvatarForm {}

async fn remove_avatar(Extension(Device(device)): Extension<Device>) -> ApiResult<Response> {
    user::remove_avatar(&device).await?;
    Ok(response::success(
        "Success remove avatar",
        serde_json::Value::Null,
    ))
}

async fn change_about(
    Extension(Device(device)): Extension<Device>,
    Body(req): Body<user::AboutRequest>,
) -> ApiResult<Response> {
    user::change_about(&device, req).await?;
    Ok(response::success(
        "Profile About updated",
        serde_json::Value::Null,
    ))
}

async fn change_avatar(
    Extension(Device(device)): Extension<Device>,
    mut body: Payload<AvatarForm>,
) -> ApiResult<Response> {
    user::change_avatar(&device, body.file("avatar")).await?;
    Ok(response::success(
        "Success change avatar",
        serde_json::Value::Null,
    ))
}

async fn my_newsletters(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let (limit, offset) = pagination::parse_collection_page(&q)?;
    let res = user::my_newsletters(&device).await?;
    Ok(response::success(
        "Success get list newsletter",
        pagination::paginate_value(res, limit, offset),
    ))
}

async fn business_profile(
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<PhoneQuery>,
) -> ApiResult<Response> {
    let res = user::business_profile(&device, &q.phone).await?;
    Ok(response::success("Success get business profile", res))
}
