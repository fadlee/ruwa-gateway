//! The shared attachment of a Blast, kept at
//! `<root>/<blast id>/<upload uuid>/attachment` until the Blast ends.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    error::{ApiError, ApiResult},
    media::{self, Upload, ffmpeg},
};

const VIDEO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Serialize, Deserialize)]
struct Asset {
    path: PathBuf,
    filename: String,
    content_type: String,
}

/// Ids this server generates: a UUID, or a SHA-256 for an Idempotency-Key.
/// Cleanup never touches a directory with another name.
fn is_job_id(name: &str) -> bool {
    let hash = name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hash || uuid::Uuid::parse_str(name).is_ok_and(|id| id.to_string() == name)
}

/// Store an upload; returns the job's `asset_json`.
pub async fn persist(root: &Path, id: &str, upload: &Upload) -> anyhow::Result<String> {
    let dir = root.join(id).join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&dir).await?;
    let asset = Asset {
        path: dir.join("attachment"),
        filename: upload.filename.clone(),
        content_type: upload.content_type.clone(),
    };
    let asset_json = serde_json::to_string(&asset)?;
    if let Err(error) = tokio::fs::write(&asset.path, &upload.bytes).await {
        remove(root, id, &asset_json);
        return Err(error.into());
    }
    Ok(asset_json)
}

pub async fn load(asset_json: &str) -> anyhow::Result<Upload> {
    let asset: Asset = serde_json::from_str(asset_json)?;
    Ok(Upload {
        bytes: tokio::fs::read(&asset.path).await?,
        filename: asset.filename,
        content_type: asset.content_type,
    })
}

/// Remove exactly the recorded upload: after a purge the same id can belong
/// to a new job.
pub fn remove(root: &Path, id: &str, asset_json: &str) {
    if asset_json.is_empty() || !is_job_id(id) {
        return;
    }
    let Ok(asset) = serde_json::from_str::<Asset>(asset_json) else {
        tracing::warn!(blast = id, "invalid blast asset metadata during cleanup");
        return;
    };
    let job = root.join(id);
    let Some(upload) = asset
        .path
        .parent()
        .filter(|dir| dir.parent() == Some(&*job))
    else {
        return;
    };
    let _ = std::fs::remove_file(&asset.path);
    // Both only succeed when empty.
    let _ = std::fs::remove_dir(upload);
    let _ = std::fs::remove_dir(job);
}

/// At startup, remove uploads no live job owns.
pub fn collect_garbage(root: &Path, live: &std::collections::HashSet<String>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && is_job_id(&name) && !live.contains(&name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// GOWA `validateMediaSource` plus the content types of each kind.
pub fn check_declared(kind: &str, upload: &Upload) -> ApiResult<()> {
    let (label, max) = match kind {
        "image" => ("Image", media::MAX_IMAGE_SIZE),
        "video" => ("Video", media::MAX_VIDEO_SIZE),
        _ => ("File", media::MAX_FILE_SIZE),
    };
    if upload.bytes.len() > max {
        return Err(ApiError::validation(format!(
            "{label} exceeds the configured size limit of {} MB",
            max / 1_000_000
        )));
    }
    match (kind, upload.content_type.as_str()) {
        ("image", "image/jpeg" | "image/jpg" | "image/png") => Ok(()),
        ("image", _) => Err(ApiError::validation(
            "your image is not allowed. please use jpg/jpeg/png",
        )),
        ("video", "video/mp4" | "video/x-matroska" | "video/avi" | "video/x-msvideo") => Ok(()),
        ("video", _) => Err(ApiError::validation(
            "your video type is not allowed. please use mp4/mkv/avi/x-msvideo",
        )),
        _ => Ok(()),
    }
}

/// Decode the attachment once per request: a valid Content-Type does not
/// mean every recipient's send can prepare it (GOWA `validateBlastAttachment`).
pub async fn check_decodable(kind: &str, upload: &Upload) -> ApiResult<()> {
    match kind {
        "image" => {
            let bytes = upload.bytes.clone();
            let ok = tokio::task::spawn_blocking(move || media::image::is_jpeg_or_png(&bytes))
                .await
                .map_err(ApiError::internal)?;
            if !ok {
                return Err(ApiError::validation(
                    "image must be a decodable JPEG or PNG within the image size limits",
                ));
            }
        }
        "video" => {
            if !ffmpeg::available() {
                return Err(ApiError::internal("ffmpeg not installed"));
            }
            let dir = tempfile::tempdir().map_err(ApiError::internal)?;
            let path = dir.path().join("video");
            tokio::fs::write(&path, &upload.bytes)
                .await
                .map_err(ApiError::internal)?;
            match tokio::time::timeout(VIDEO_TIMEOUT, ffmpeg::video_thumbnail(&path)).await {
                Ok(Ok(_)) => {}
                Ok(Err(_)) => {
                    return Err(ApiError::validation("video must contain a decodable frame"));
                }
                Err(_) => {
                    return Err(ApiError::new(
                        axum::http::StatusCode::GATEWAY_TIMEOUT,
                        "GATEWAY_TIMEOUT",
                        "context deadline exceeded",
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uploads_are_removed_only_by_their_own_job() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let id = uuid::Uuid::new_v4().to_string();
        let upload = Upload {
            filename: "a.txt".into(),
            content_type: "text/plain".into(),
            bytes: b"hi".to_vec(),
        };
        let first = persist(root, &id, &upload).await.unwrap();
        let second = persist(root, &id, &upload).await.unwrap();
        remove(root, &id, &first);
        assert!(load(&first).await.is_err());
        assert_eq!(load(&second).await.unwrap().bytes, b"hi");
        // Another job's metadata cannot reach this upload.
        remove(root, &uuid::Uuid::new_v4().to_string(), &second);
        assert!(load(&second).await.is_ok());
        remove(root, &id, &second);
        assert!(!root.join(&id).exists());
    }

    #[tokio::test]
    async fn garbage_collection_keeps_live_and_unknown_directories() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let live = "a".repeat(64);
        let dead = "b".repeat(64);
        for name in [&live, &dead, "notes"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        collect_garbage(root, &[live.clone()].into());
        assert!(root.join(live).exists());
        assert!(!root.join(dead).exists());
        assert!(root.join("notes").exists());
    }
}
