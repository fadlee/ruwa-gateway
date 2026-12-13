//! GOWA v10 offset pagination (`{ data, pagination }`) and strict query parsing.

use std::collections::HashMap;

use serde::Serialize;

use crate::error::{ApiError, ApiResult};

pub const DEFAULT_PAGE_LIMIT: i64 = 25;
pub const MAX_PAGE_LIMIT: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Pagination {
    pub limit: i64,
    pub offset: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    pub pagination: Pagination,
}

/// Parses `limit` (1..=100, default 25) and `offset` (>= 0, default 0) for
/// database-backed lists (`/chats`, `/chat/{jid}/messages`, `/send/schedules`,
/// `/call/logs`). Rejects empty values, zero limit, negatives, and invalid ints.
pub fn parse_db_page(q: &HashMap<String, String>) -> ApiResult<(i64, i64)> {
    let limit = match q.get("limit") {
        None => DEFAULT_PAGE_LIMIT,
        Some(raw) => {
            let v = parse_i64("limit", raw)?;
            if !(1..=MAX_PAGE_LIMIT).contains(&v) {
                return Err(ApiError::validation(format!(
                    "limit must be between 1 and {MAX_PAGE_LIMIT}"
                )));
            }
            v
        }
    };
    let offset = parse_offset(q)?;
    Ok((limit, offset))
}

/// Parses `limit` (0..=100, default 0 = all items) and `offset` (>= 0, default 0)
/// for full collections (`/devices`, `/user/my/groups`, `/group/participants`,
/// `/group/participant-requests`, `/user/my/contacts*`, `/user/my/blocklist`,
/// `/user/my/newsletters`, `/newsletter/live-updates`).
pub fn parse_collection_page(q: &HashMap<String, String>) -> ApiResult<(i64, i64)> {
    let limit = match q.get("limit") {
        None => 0,
        Some(raw) => {
            let v = parse_i64("limit", raw)?;
            if !(0..=MAX_PAGE_LIMIT).contains(&v) {
                return Err(ApiError::validation(format!(
                    "limit must be between 0 and {MAX_PAGE_LIMIT}"
                )));
            }
            v
        }
    };
    let offset = parse_offset(q)?;
    Ok((limit, offset))
}

fn parse_offset(q: &HashMap<String, String>) -> ApiResult<i64> {
    match q.get("offset") {
        None => Ok(0),
        Some(raw) => {
            let v = parse_i64("offset", raw)?;
            if v < 0 {
                return Err(ApiError::validation("offset must be >= 0"));
            }
            Ok(v)
        }
    }
}

fn parse_i64(name: &str, raw: &str) -> ApiResult<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::validation(format!("{name} cannot be empty")));
    }
    trimmed
        .parse::<i64>()
        .map_err(|_| ApiError::validation(format!("{name} must be an integer")))
}

/// Strict Go `strconv.ParseBool` for optional query filters (`archived`,
/// `has_media`, `media_only`, `is_from_me`). Omitted → `Ok(None)`; present but
/// empty or invalid → HTTP 400.
pub fn parse_opt_bool(q: &HashMap<String, String>, key: &str) -> ApiResult<Option<bool>> {
    let Some(raw) = q.get(key) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    match trimmed {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(Some(true)),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(Some(false)),
        _ => Err(ApiError::validation(format!("{key} must be a boolean"))),
    }
}

/// Slices an in-memory collection into a v10 `Page<T>`.
pub fn paginate<T>(items: Vec<T>, limit: i64, offset: i64) -> Page<T> {
    let total = items.len() as i64;
    let skip = (offset.max(0) as usize).min(items.len());
    let iter = items.into_iter().skip(skip);
    let data: Vec<T> = if limit > 0 {
        iter.take(limit as usize).collect()
    } else {
        iter.collect()
    };
    Page {
        data,
        pagination: Pagination {
            limit,
            offset,
            total,
        },
    }
}

/// Extracts an array from either `Value::Array` or `{"data": [...]}` (null → empty)
/// and returns a v10 `Page<serde_json::Value>`.
pub fn paginate_value(
    value: serde_json::Value,
    limit: i64,
    offset: i64,
) -> Page<serde_json::Value> {
    let items = match value {
        serde_json::Value::Array(arr) => arr,
        serde_json::Value::Object(mut map) => match map.remove("data") {
            Some(serde_json::Value::Array(arr)) => arr,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    paginate(items, limit, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn db_page_validation() {
        assert_eq!(parse_db_page(&map(&[])).unwrap(), (25, 0));
        assert_eq!(
            parse_db_page(&map(&[("limit", "50"), ("offset", "10")])).unwrap(),
            (50, 10)
        );
        assert!(parse_db_page(&map(&[("limit", "0")])).is_err());
        assert!(parse_db_page(&map(&[("limit", "")])).is_err());
        assert!(parse_db_page(&map(&[("limit", "101")])).is_err());
        assert!(parse_db_page(&map(&[("offset", "-1")])).is_err());
        assert!(parse_db_page(&map(&[("offset", "")])).is_err());
    }

    #[test]
    fn collection_page_and_slicing() {
        assert_eq!(parse_collection_page(&map(&[])).unwrap(), (0, 0));
        assert_eq!(
            parse_collection_page(&map(&[("limit", "0")])).unwrap(),
            (0, 0)
        );
        assert!(parse_collection_page(&map(&[("limit", "101")])).is_err());

        let page = paginate(vec![1, 2, 3, 4, 5], 2, 2);
        assert_eq!(page.data, vec![3, 4]);
        assert_eq!(
            page.pagination,
            Pagination {
                limit: 2,
                offset: 2,
                total: 5
            }
        );

        let all = paginate(vec![1, 2, 3], 0, 0);
        assert_eq!(all.data, vec![1, 2, 3]);
        assert_eq!(all.pagination.limit, 0);
        assert_eq!(all.pagination.total, 3);
    }

    #[test]
    fn strict_opt_bool() {
        assert_eq!(parse_opt_bool(&map(&[]), "archived").unwrap(), None);
        assert_eq!(
            parse_opt_bool(&map(&[("archived", "true")]), "archived").unwrap(),
            Some(true)
        );
        assert_eq!(
            parse_opt_bool(&map(&[("archived", "false")]), "archived").unwrap(),
            Some(false)
        );
        assert!(parse_opt_bool(&map(&[("archived", "")]), "archived").is_err());
        assert!(parse_opt_bool(&map(&[("archived", "yes")]), "archived").is_err());
    }
}
