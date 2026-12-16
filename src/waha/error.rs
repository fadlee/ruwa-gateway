//! Errors in WAHA's shapes: NestJS `HttpException` bodies
//! (`{statusCode, message, error}`, or the object WAHA passed) and its
//! `AllExceptionsFilter` body for unexpected failures.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::error::ApiError;

#[derive(Debug)]
pub struct WahaError {
    pub status: StatusCode,
    pub body: Value,
}

pub type WahaResult<T> = Result<T, WahaError>;

impl WahaError {
    /// NestJS `new HttpException('message', status)`.
    pub fn http(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            body: json!({
                "statusCode": status.as_u16(),
                "message": message.into(),
                "error": status.canonical_reason().unwrap_or_default(),
            }),
        }
    }

    /// NestJS exception built from an object: the object is the body.
    pub fn object(status: StatusCode, body: Value) -> Self {
        Self { status, body }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::http(StatusCode::NOT_FOUND, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::http(StatusCode::BAD_REQUEST, message)
    }

    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self::http(StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    /// `NotImplementedByEngineError`: what the GOWS engine does not offer.
    pub fn not_implemented() -> Self {
        Self::http(
            StatusCode::NOT_IMPLEMENTED,
            format!(
                "The method is not implemented by '{}' engine. Check the docs and try another engine: https://waha.devlike.pro/",
                super::ENGINE
            ),
        )
    }

    pub fn unauthorized() -> Self {
        Self::object(
            StatusCode::UNAUTHORIZED,
            json!({"message": "Unauthorized", "statusCode": 401}),
        )
    }

    /// `AllExceptionsFilter` for a non-HTTP error.
    pub fn internal(message: impl ToString) -> Self {
        Self::object(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "statusCode": 500,
                "timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "exception": {"message": message.to_string(), "name": "Error"},
                "version": super::environment(),
            }),
        )
    }
}

/// GOWA usecase errors: validation stays a 400, a session that is not ready
/// becomes WAHA's 422, the rest keep their status with WAHA's body.
impl From<ApiError> for WahaError {
    fn from(e: ApiError) -> Self {
        match e.status {
            StatusCode::INTERNAL_SERVER_ERROR => Self::internal(e.message),
            StatusCode::CONFLICT if e.code == "DEVICE_NOT_READY" => Self::object(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({
                    "error": "Session status is not as expected. Try again later or restart the session",
                    "message": e.message,
                }),
            ),
            status => Self::http(status, e.message),
        }
    }
}

impl From<anyhow::Error> for WahaError {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(format!("{e:#}"))
    }
}

impl IntoResponse for WahaError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}
