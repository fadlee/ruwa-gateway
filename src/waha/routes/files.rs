//! Downloaded media (`/api/files/{session}/{file}`), behind the API key, and
//! its cleanup after `WHATSAPP_FILES_LIFETIME`.

use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::Path,
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};

use super::St;
use crate::waha::{
    error::{WahaError, WahaResult},
    session::Waha,
};
use axum::extract::State;

pub fn routes() -> Router<Arc<Waha>> {
    Router::new().route("/api/files/{session}/{file}", get(serve))
}

fn safe(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains(['/', '\\'])
        && !segment.contains('\0')
}

async fn serve(
    State(waha): St,
    Path((session, file)): Path<(String, String)>,
) -> WahaResult<Response> {
    if !safe(&session) || !safe(&file) {
        return Err(WahaError::not_found("File not found"));
    }
    let path = waha.settings.files_dir.join(&session).join(&file);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| WahaError::not_found("File not found"))?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    Ok(([(header::CONTENT_TYPE, mime.to_string())], bytes).into_response())
}

/// Delete media files older than `lifetime`, checking every minute.
pub fn start_cleanup(dir: PathBuf, lifetime: Duration) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60).min(lifetime));
        loop {
            tick.tick().await;
            let dir = dir.clone();
            let _ = tokio::task::spawn_blocking(move || sweep(&dir, lifetime)).await;
        }
    });
}

fn sweep(dir: &std::path::Path, lifetime: Duration) {
    let Ok(sessions) = std::fs::read_dir(dir) else {
        return;
    };
    for session in sessions.flatten() {
        let Ok(files) = std::fs::read_dir(session.path()) else {
            continue;
        };
        for file in files.flatten() {
            let old = file
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age >= lifetime);
            if old {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_are_checked() {
        assert!(safe("default"));
        assert!(safe("false_1@c.us_AAA.jpeg"));
        assert!(!safe(".."));
        assert!(!safe("a/b"));
        assert!(!safe(""));
    }

    #[test]
    fn sweep_removes_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("s");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("a.bin"), b"x").unwrap();
        sweep(dir.path(), Duration::from_secs(3600));
        assert!(session.join("a.bin").exists());
        sweep(dir.path(), Duration::ZERO);
        assert!(!session.join("a.bin").exists());
    }
}
