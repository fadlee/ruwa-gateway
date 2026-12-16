//! `👤 Contacts` → `/api/{session}/lids*`: the session's known LID ↔ phone
//! number mappings (GOWS `getAllLids`, `findPNByLid`, `findLIDByPhoneNumber`),
//! read from the SDK's LID-PN store.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::St;
use crate::{
    usecase::send::must_login,
    waha::{
        error::{WahaError, WahaResult},
        ids,
        session::Waha,
    },
};

pub fn routes() -> Router<Arc<Waha>> {
    Router::new()
        .route("/api/{session}/lids", get(all))
        .route("/api/{session}/lids/count", get(count))
        .route("/api/{session}/lids/pn/{phone}", get(by_phone))
        .route("/api/{session}/lids/{lid}", get(by_lid))
}

/// `LidToPhoneNumber`.
pub fn mapping_json(lid: Option<&str>, pn: Option<&str>) -> Value {
    json!({"lid": lid, "pn": pn})
}

/// One stored mapping (`user` parts) → `LidToPhoneNumber`.
fn entry_json(lid_user: &str, pn_user: &str) -> Value {
    json!({"lid": format!("{lid_user}@lid"), "pn": format!("{pn_user}@c.us")})
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ListQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

/// `PaginatorInMemory` with `sortBy=lid`, ascending; `limit=0` = no limit.
pub fn paginate(mut rows: Vec<Value>, limit: usize, offset: usize) -> Vec<Value> {
    rows.sort_by(|a, b| a["lid"].as_str().cmp(&b["lid"].as_str()));
    if limit == 0 {
        return rows;
    }
    rows.into_iter().skip(offset).take(limit).collect()
}

async fn mappings(
    waha: &Waha,
    name: &str,
) -> WahaResult<Vec<crate::wa::sdk::wacore::store::traits::LidPnMappingEntry>> {
    let session = waha.working(name).await?;
    let client = must_login(&session.device)?;
    client
        .persistence_manager()
        .backend()
        .get_all_lid_mappings()
        .await
        .map_err(WahaError::internal)
}

/// `GET /api/{session}/lids?limit=100&offset=0`.
async fn all(
    State(waha): St,
    Path(name): Path<String>,
    Query(q): Query<ListQuery>,
) -> WahaResult<Json<Value>> {
    let rows = mappings(&waha, &name)
        .await?
        .iter()
        .map(|m| entry_json(&m.lid, &m.phone_number))
        .collect();
    Ok(Json(Value::Array(paginate(
        rows,
        q.limit.unwrap_or(100),
        q.offset.unwrap_or(0),
    ))))
}

/// `GET /api/{session}/lids/count` → `{count}`.
async fn count(State(waha): St, Path(name): Path<String>) -> WahaResult<Json<Value>> {
    let count = mappings(&waha, &name).await?.len();
    Ok(Json(json!({"count": count})))
}

/// `GET /api/{session}/lids/{lid}`: a bare user gets `@lid`; anything else
/// not ending in `@lid` is a 422.
async fn by_lid(
    State(waha): St,
    Path((name, lid)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    let lid = if lid.contains('@') {
        lid
    } else {
        format!("{lid}@lid")
    };
    if !lid.ends_with("@lid") {
        return Err(WahaError::unprocessable(
            "Invalid LID - it must end with @lid",
        ));
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let jid = crate::wa::jid::parse_jid(&lid).map_err(WahaError::bad_request)?;
    let pn = client
        .get_lid_pn_entry(&jid.to_non_ad())
        .await
        .map_err(WahaError::internal)?
        .map(|e| format!("{}@c.us", e.phone_number));
    Ok(Json(mapping_json(Some(&lid), pn.as_deref())))
}

/// `GET /api/{session}/lids/pn/{phoneNumber}`: a LID answers itself.
async fn by_phone(
    State(waha): St,
    Path((name, phone)): Path<(String, String)>,
) -> WahaResult<Json<Value>> {
    if phone.ends_with("@lid") {
        return Ok(Json(mapping_json(Some(&phone), None)));
    }
    let session = waha.working(&name).await?;
    let client = must_login(&session.device)?;
    let pn = ids::to_jid(&phone);
    let jid = crate::wa::jid::parse_jid(&pn).map_err(WahaError::bad_request)?;
    let lid = client
        .get_lid_pn_entry(&jid.to_non_ad())
        .await
        .map_err(WahaError::internal)?
        .map(|e| format!("{}@lid", e.lid));
    Ok(Json(mapping_json(lid.as_deref(), Some(&ids::to_cus(&pn)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paginate_sorts_by_lid() {
        let rows = vec![
            entry_json("3", "30"),
            entry_json("1", "10"),
            entry_json("2", "20"),
        ];
        let page = paginate(rows.clone(), 2, 1);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0]["lid"], "2@lid");
        assert_eq!(page[1]["pn"], "30@c.us");
        assert_eq!(paginate(rows, 0, 5).len(), 3);
    }
}
