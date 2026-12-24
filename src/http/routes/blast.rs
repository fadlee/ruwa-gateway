//! `/send/blasts*` endpoints (GOWA `ui/rest/blast.go`).

use std::collections::{BTreeMap, HashMap};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};

use crate::{
    error::{ApiError, ApiResult},
    http::{
        AppState, device_scope::Device, idempotency::IDEMPOTENCY_KEY_HEADER, response,
        response::Envelope,
    },
    media::{self, Upload},
    storage::blast::Action,
    usecase::blast::{BlastRequest, Filter, csv::valid_text},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/send/blasts/preview", post(preview))
        .route("/send/blasts", get(list).post(create))
        .route("/send/blasts/{id}", get(show))
        .route("/send/blasts/{id}/recipients", get(recipients))
        .route("/send/blasts/{id}/pause", post(pause))
        .route("/send/blasts/{id}/resume", post(resume))
        .route("/send/blasts/{id}/cancel", post(cancel))
        // The whole body counts, as `max_video_size` in `/app/info` says.
        .layer(DefaultBodyLimit::max(media::MAX_VIDEO_SIZE))
        .layer(middleware::from_fn(check_idempotency_key))
}

/// The Blast routes take one non-empty Idempotency-Key or none.
async fn check_idempotency_key(req: Request, next: Next) -> Response {
    let mut keys = req.headers().get_all(IDEMPOTENCY_KEY_HEADER).iter();
    let valid = match (keys.next(), keys.next()) {
        (None, _) => true,
        (Some(key), None) => {
            (1..=255).contains(&key.len())
                && key.as_bytes().iter().all(|b| (0x20..=0x7e).contains(b))
        }
        _ => false,
    };
    if valid {
        return next.run(req).await;
    }
    let body = Envelope {
        code: "INVALID_IDEMPOTENCY_KEY".into(),
        message: "Provide a single Idempotency-Key of 1-255 printable ASCII characters".into(),
        results: None,
    };
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

enum FormError {
    /// Plain text, as Fiber answers a body over its limit.
    TooLarge,
    Api(ApiError),
}

impl From<ApiError> for FormError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl IntoResponse for FormError {
    fn into_response(self) -> Response {
        match self {
            Self::TooLarge => {
                (StatusCode::PAYLOAD_TOO_LARGE, "Request Entity Too Large").into_response()
            }
            Self::Api(error) => error.into_response(),
        }
    }
}

fn invalid<T>(message: &str) -> Result<T, FormError> {
    Err(ApiError::validation(message).into())
}

fn broken(error: axum::extract::multipart::MultipartError) -> FormError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        FormError::TooLarge
    } else {
        not_a_form()
    }
}

fn not_a_form() -> FormError {
    ApiError::validation("send one recipients_csv file using multipart/form-data").into()
}

/// GOWA `blastRequest`: known fields only, each at most once, and one
/// attachment named after `message_type`.
async fn read_form(req: Request, create: bool) -> Result<BlastRequest, FormError> {
    let mut form = Multipart::from_request(req, &())
        .await
        .map_err(|_| not_a_form())?;
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut files: Vec<(String, Upload)> = Vec::new();
    let mut repeated = false;
    while let Some(part) = form.next_field().await.map_err(broken)? {
        let name = part.name().unwrap_or_default().to_owned();
        let filename = part
            .file_name()
            .filter(|f| !f.is_empty())
            .map(str::to_owned);
        let content_type = part.content_type().unwrap_or_default().to_owned();
        let bytes = part.bytes().await.map_err(broken)?;
        if let Some(filename) = filename {
            // Browsers may send a path; only its last part is the name.
            let filename = filename.rsplit(['/', '\\']).next().unwrap_or_default();
            let upload = Upload {
                filename: filename.to_owned(),
                content_type,
                bytes: bytes.to_vec(),
            };
            files.push((name, upload));
            continue;
        }
        if name == "name" && !valid_text(&bytes) {
            return invalid("blast name must be UTF-8 without NUL bytes");
        }
        if name == "template" && !valid_text(&bytes) {
            return invalid("blast template must be UTF-8 without NUL bytes");
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        repeated |= fields.insert(name, text).is_some();
    }
    let is_csv = |(name, _): &(String, Upload)| name == "recipients_csv";
    if files.iter().filter(|f| is_csv(f)).count() != 1 {
        return Err(not_a_form());
    }
    if repeated {
        return invalid("duplicate blast field");
    }
    for (name, value) in &fields {
        match name.as_str() {
            "name" | "message_type" | "template" | "timezone" | "interval_seconds" => {}
            // Only an omitted timestamp selects immediate delivery.
            "scheduled_at" if value.trim().is_empty() => {
                return invalid("scheduled_at must be a future RFC3339 timestamp or omitted");
            }
            "scheduled_at" => {}
            "sender_ref" if create && !value.is_empty() => {}
            "sender_ref" => {
                return invalid("sender_ref must be the value from a full preview");
            }
            _ => return invalid("unexpected blast form field"),
        }
    }
    let interval_seconds = match fields.get("interval_seconds").map(|v| v.parse::<i64>()) {
        None => None,
        Some(Ok(n)) => Some(n),
        Some(Err(_)) => return invalid("interval_seconds must be an integer"),
    };
    let mut take = |name: &str| fields.remove(name).unwrap_or_default();
    let mut blast = BlastRequest {
        name: take("name"),
        sender_ref: take("sender_ref"),
        message_type: take("message_type"),
        template: take("template"),
        scheduled_at: take("scheduled_at"),
        timezone: take("timezone"),
        interval_seconds,
        ..Default::default()
    };
    for (name, upload) in files {
        if name == "recipients_csv" {
            blast.csv = upload;
        } else if blast.media.is_none()
            && name == blast.message_type
            && ["image", "video", "file"].contains(&name.as_str())
        {
            blast.media = Some(upload);
        } else {
            return invalid("expected one attachment matching message_type");
        }
    }
    Ok(blast)
}

async fn preview(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    req: Request,
) -> Result<Response, FormError> {
    let form = read_form(req, false).await?;
    let preview = state.blasts.preview(&device, form).await?;
    Ok(response::success("Blast preview generated", preview))
}

async fn create(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    headers: HeaderMap,
    req: Request,
) -> Result<Response, FormError> {
    let key = headers
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|v| v.to_str().ok());
    let form = read_form(req, true).await?;
    let blast = state.blasts.create(&device, form, key).await?;
    Ok(response::success("Blast created", blast))
}

fn filter(q: &HashMap<String, String>) -> ApiResult<Filter> {
    // GOWA `pageQueryInt`: an explicit limit of 0 is refused, not read as
    // the default.
    let int = |key: &str| match q.get(key).map(|v| v.trim()) {
        None => Ok(None),
        Some(v) => v
            .parse::<i64>()
            .map(Some)
            .map_err(|_| ApiError::validation(format!("{key}: must be an integer."))),
    };
    let limit = int("limit")?;
    if limit == Some(0) {
        return Err(ApiError::validation("limit: must be no less than 1."));
    }
    Ok(Filter {
        status: q
            .get("status")
            .map(|v| v.trim().to_owned())
            .unwrap_or_default(),
        limit,
        offset: int("offset")?.unwrap_or_default(),
    })
}

async fn list(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let page = state.blasts.list(&device, &filter(&q)?).await?;
    Ok(response::success("Blasts fetched", page))
}

async fn show(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let blast = state.blasts.get(&device, &id).await?;
    Ok(response::success("Blast fetched", blast))
}

async fn recipients(
    State(state): State<AppState>,
    Extension(Device(device)): Extension<Device>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    let page = state.blasts.recipients(&device, &id, &filter(&q)?).await?;
    Ok(response::success("Blast recipients fetched", page))
}

async fn act(
    state: AppState,
    Device(device): Device,
    id: String,
    action: Action,
) -> ApiResult<Response> {
    let blast = state.blasts.action(&device, &id, action).await?;
    Ok(response::success("Blast updated", blast))
}

async fn pause(
    State(state): State<AppState>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    act(state, device, id, Action::Pause).await
}

async fn resume(
    State(state): State<AppState>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    act(state, device, id, Action::Resume).await
}

async fn cancel(
    State(state): State<AppState>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    act(state, device, id, Action::Cancel).await
}
