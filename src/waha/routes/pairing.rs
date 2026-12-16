//! `📱 Pairing` (`/api/{session}/auth/*`).

use axum::{
    Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use image::Luma;
use qrcode::{EcLevel, QrCode};
use serde::Deserialize;
use serde_json::json;

use super::{Body, St};
use crate::waha::{
    error::{WahaError, WahaResult},
    session::{Status, Waha},
};
use axum::extract::State;

pub fn routes() -> Router<std::sync::Arc<Waha>> {
    Router::new()
        .route("/api/{session}/auth/qr", get(qr))
        .route("/api/{session}/auth/request-code", post(request_code))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct QrQuery {
    format: Option<String>,
}

pub fn qr_png(code: &str) -> anyhow::Result<Vec<u8>> {
    let matrix = QrCode::with_error_correction_level(code.as_bytes(), EcLevel::M)?;
    let image = matrix.render::<Luma<u8>>().min_dimensions(512, 512).build();
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// PNG by default, `Base64File` with `Accept: application/json`, or
/// `{value}` with `format=raw`. Only in `SCAN_QR_CODE`.
async fn qr(
    State(waha): St,
    Path(name): Path<String>,
    Query(q): Query<QrQuery>,
    headers: HeaderMap,
) -> WahaResult<Response> {
    let session = waha.get_or_404(&name).await?;
    waha.wait_status(&session, &[Status::ScanQrCode]).await?;
    let code = session
        .device
        .qr
        .borrow()
        .as_ref()
        .map(|q| q.code.clone())
        .ok_or_else(|| WahaError::unprocessable("QR code is not available yet"))?;
    if q.format.as_deref() == Some("raw") {
        return Ok(Json(json!({"value": code})).into_response());
    }
    let png = qr_png(&code).map_err(WahaError::internal)?;
    if headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) == Some("application/json") {
        return Ok(Json(json!({
            "mimetype": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(png),
        }))
        .into_response());
    }
    Ok(([(header::CONTENT_TYPE, "image/png")], png).into_response())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RequestCodeRequest {
    phone_number: String,
    #[allow(dead_code)]
    method: Option<String>,
}

/// GOWS `requestCode`: only while waiting for a QR scan.
async fn request_code(
    State(waha): St,
    Path(name): Path<String>,
    Body(req): Body<RequestCodeRequest>,
) -> WahaResult<impl IntoResponse> {
    let session = waha.get_or_404(&name).await?;
    if session.status() == Status::Starting {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            waha.wait_status(&session, &[Status::ScanQrCode]),
        )
        .await;
    }
    let status = session.status();
    if status != Status::ScanQrCode {
        return Err(WahaError::unprocessable(format!(
            "Can request code only in SCAN_QR_CODE status. The current status is {}",
            status.as_str()
        )));
    }
    let phone: String = req
        .phone_number
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let code = crate::usecase::app::login_with_code(&waha.manager, &session.device, &phone)
        .await
        .map_err(WahaError::from)?;
    tracing::info!(session = %name, "Your code: {code}");
    Ok(Json(json!({"code": code})))
}
