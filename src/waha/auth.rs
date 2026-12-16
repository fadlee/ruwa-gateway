//! WAHA API key (`X-Api-Key` header or `x-api-key` query): required on
//! `/api/*` and `/health`, except for `WHATSAPP_API_KEY_EXCLUDE_PATH`.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha512};
use subtle::ConstantTimeEq;

use super::{config::ApiKey, error::WahaError};

#[derive(Debug, Clone)]
pub struct Auth {
    pub key: ApiKey,
    pub excluded: Vec<String>,
}

impl Auth {
    fn protects(&self, path: &str) -> bool {
        if matches!(self.key, ApiKey::None) {
            return false;
        }
        if self.excluded.iter().any(|p| p == path) {
            return false;
        }
        path == "/health" || path == "/api" || path.starts_with("/api/")
    }

    pub fn accepts(&self, given: &str) -> bool {
        match &self.key {
            ApiKey::None => true,
            ApiKey::Plain(key) => {
                !given.is_empty() && bool::from(given.as_bytes().ct_eq(key.as_bytes()))
            }
            ApiKey::Sha512(hash) => {
                let digest = hex::encode(Sha512::digest(given.as_bytes()));
                !given.is_empty() && bool::from(digest.as_bytes().ct_eq(hash.as_bytes()))
            }
        }
    }
}

fn query_key(query: Option<&str>) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes())
        .find(|(k, _)| k == "x-api-key")
        .map(|(_, v)| v.into_owned())
}

pub async fn require_key(State(auth): State<Arc<Auth>>, req: Request, next: Next) -> Response {
    if !auth.protects(req.uri().path()) {
        return next.run(req).await;
    }
    let given = req
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| query_key(req.uri().query()))
        .unwrap_or_default();
    if auth.accepts(&given) {
        next.run(req).await
    } else {
        WahaError::unauthorized().into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_hashed_keys() {
        let plain = Auth {
            key: ApiKey::Plain("secret".into()),
            excluded: vec!["/api/files".into()],
        };
        assert!(plain.accepts("secret"));
        assert!(!plain.accepts("Secret"));
        assert!(!plain.accepts(""));
        assert!(plain.protects("/api/sessions"));
        assert!(plain.protects("/health"));
        assert!(!plain.protects("/ping"));
        assert!(!plain.protects("/api/files"));

        let hashed = Auth {
            key: ApiKey::Sha512(hex::encode(Sha512::digest(b"secret"))),
            excluded: vec![],
        };
        assert!(hashed.accepts("secret"));
        assert!(!hashed.accepts("nope"));

        let open = Auth {
            key: ApiKey::None,
            excluded: vec![],
        };
        assert!(!open.protects("/api/sessions"));
    }

    #[test]
    fn query_param() {
        assert_eq!(
            query_key(Some("a=1&x-api-key=k%20y")).as_deref(),
            Some("k y")
        );
        assert_eq!(query_key(Some("a=1")), None);
    }
}
