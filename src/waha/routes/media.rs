//! `🖼️ Media` (`/api/{session}/media/convert/*`): converts a file to the
//! format WhatsApp plays (`media.controller.ts`). The answer is the file, or
//! `Base64File` for `Accept: application/json` (`BufferResponseInterceptor`).

use std::{path::Path as FsPath, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

use super::{Body, St};
use crate::{
    media::{self, ffmpeg},
    waha::{
        error::{WahaError, WahaResult},
        session::Waha,
    },
};

pub const VOICE_MIME: &str = "audio/ogg; codecs=opus";
pub const VIDEO_MIME: &str = "video/mp4";

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/media/convert/voice", post(voice))
        .route("/api/{session}/media/convert/video", post(video))
}

/// `VoiceFileDTO` / `VideoFileDTO`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileBody {
    url: Option<String>,
    data: Option<String>,
}

impl FileBody {
    /// WAHA `buffer`: the URL wins over the data.
    async fn bytes(self, max: usize) -> WahaResult<Vec<u8>> {
        if let Some(url) = self.url {
            return media::fetch::download(&url, max)
                .await
                .map(|u| u.bytes)
                .map_err(|e| WahaError::internal(format!("{e:#}")));
        }
        if let Some(data) = self.data {
            let payload = data
                .split_once(";base64,")
                .map_or(data.as_str(), |(_, b)| b);
            return base64::engine::general_purpose::STANDARD
                .decode(payload.trim())
                .map_err(|e| WahaError::bad_request(format!("data must be base64: {e}")));
        }
        Err(WahaError::unprocessable(
            "Either \"url\" or \"data\" must be specified.",
        ))
    }
}

/// The converted file, or `Base64File` when the client accepts exactly
/// `application/json`.
pub fn file_response(headers: &HeaderMap, bytes: Vec<u8>, mime: &str, filename: &str) -> Response {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if accept == "application/json" {
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return (
            StatusCode::CREATED,
            Json(json!({"mimetype": mime, "data": data})),
        )
            .into_response();
    }
    (
        StatusCode::CREATED,
        [
            (header::CONTENT_TYPE, mime.to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        bytes,
    )
        .into_response()
}

async fn convert(
    waha: &Waha,
    name: &str,
    body: FileBody,
    max: usize,
    run: impl AsyncFnOnce(&FsPath) -> anyhow::Result<Vec<u8>>,
) -> WahaResult<Vec<u8>> {
    waha.working(name).await?;
    let bytes = body.bytes(max).await?;
    let dir = tempfile::tempdir().map_err(WahaError::internal)?;
    let input = dir.path().join("input");
    tokio::fs::write(&input, &bytes)
        .await
        .map_err(WahaError::internal)?;
    run(&input)
        .await
        .map_err(|e| WahaError::internal(format!("{e:#}")))
}

async fn voice(
    State(waha): St,
    Path(name): Path<String>,
    headers: HeaderMap,
    Body(body): Body<FileBody>,
) -> WahaResult<Response> {
    let out = convert(&waha, &name, body, media::MAX_FILE_SIZE, async |p| {
        ffmpeg::to_ogg_opus(p).await
    })
    .await?;
    Ok(file_response(&headers, out, VOICE_MIME, "output.opus"))
}

async fn video(
    State(waha): St,
    Path(name): Path<String>,
    headers: HeaderMap,
    Body(body): Body<FileBody>,
) -> WahaResult<Response> {
    let out = convert(&waha, &name, body, media::MAX_VIDEO_SIZE, async |p| {
        ffmpeg::to_whatsapp_mp4(p).await
    })
    .await?;
    Ok(file_response(&headers, out, VIDEO_MIME, "output.mp4"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn needs_url_or_data() {
        let e = FileBody::default().bytes(10).await.unwrap_err();
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            e.body["message"],
            "Either \"url\" or \"data\" must be specified."
        );
        let body = FileBody {
            url: None,
            data: Some("data:audio/wav;base64,AQID".into()),
        };
        assert_eq!(body.bytes(10).await.unwrap(), vec![1, 2, 3]);
    }

    /// Converts a generated tone and a generated clip when ffmpeg is there.
    #[tokio::test]
    async fn converts_with_ffmpeg() {
        if !ffmpeg::available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.wav");
        let mp4 = dir.path().join("in.mkv");
        for (args, out) in [
            (vec!["-f", "lavfi", "-i", "sine=duration=1"], &wav),
            (
                vec!["-f", "lavfi", "-i", "testsrc=duration=1:size=101x75:rate=5"],
                &mp4,
            ),
        ] {
            let status = std::process::Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error"])
                .args(args)
                .arg("-y")
                .arg(out)
                .status()
                .unwrap();
            assert!(status.success());
        }
        let ogg = ffmpeg::to_ogg_opus(&wav).await.unwrap();
        assert!(ogg.starts_with(b"OggS"));
        let video = ffmpeg::to_whatsapp_mp4(&mp4).await.unwrap();
        assert_eq!(&video[4..8], b"ftyp");
    }
}
