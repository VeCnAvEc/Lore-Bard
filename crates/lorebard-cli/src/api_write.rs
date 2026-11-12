//! Write endpoints of the web API: edit modules and log entries from the browser.
//! Guarded by `X-Lore-Write: 1` (see `serve::write_guard`).

use crate::context;
use crate::serve::{ws, ApiResult, AppError, Params, Shared};
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lorebard_core::layout::{self, Point};
use lorebard_core::model::{EntryPatch, ModulePatch, NewEntry, RiskFilter, RiskStatus};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn id_param(q: &std::collections::HashMap<String, String>) -> Result<String, AppError> {
    q.get("id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::bad(anyhow::anyhow!("`id` is required")))
}

fn not_found(what: &str, id: &str) -> AppError {
    AppError(StatusCode::NOT_FOUND, anyhow::anyhow!("no {what} `{id}`"))
}

/// `PUT /api/module?id=` — body: `ModulePatch` fields (without `id`); creates or updates.
pub async fn put_module(s: Shared, Query(q): Params, Json(mut body): Json<Value>) -> Result<Response, AppError> {
    let ws = ws(&s, &q)?;
    let Value::Object(map) = &mut body else { return Err(AppError::bad(anyhow::anyhow!("expected a JSON object"))) };
    map.insert("id".into(), json!(id_param(&q)?));
    let patch: ModulePatch = serde_json::from_value(body).map_err(AppError::bad)?;
    let (module, created) = ws.upsert_module(patch).map_err(AppError::bad)?;
    let status = if created { StatusCode::CREATED } else { StatusCode::OK };
    Ok((status, Json(module)).into_response())
}

/// `POST /api/entries` — body: `NewEntry`. Author defaults to the git user of the context repo.
pub async fn post_entry(s: Shared, Query(q): Params, Json(mut new): Json<NewEntry>) -> Result<Response, AppError> {
    let ws = ws(&s, &q)?;
    if new.agent.as_deref().is_none_or(str::is_empty) {
        new.agent = Some("web".into());
    }
    if new.author.as_deref().is_none_or(str::is_empty) {
        new.author = context::git_user(&ws.root);
    }
    let entry = ws.add_entry(new).map_err(AppError::bad)?;
    Ok((StatusCode::CREATED, Json(entry)).into_response())
}

pub async fn get_entry(s: Shared, Query(q): Params) -> ApiResult {
    let id = id_param(&q)?;
    let entry = ws(&s, &q)?.entry(&id)?.ok_or_else(|| not_found("entry", &id))?;
    Ok(Json(serde_json::to_value(entry)?))
}

/// `PUT /api/entry?id=` — body: `EntryPatch`; id, date and file are preserved.
pub async fn put_entry(s: Shared, Query(q): Params, Json(patch): Json<EntryPatch>) -> ApiResult {
    let ws = ws(&s, &q)?;
    let id = id_param(&q)?;
    ws.entry(&id)?.ok_or_else(|| not_found("entry", &id))?;
    Ok(Json(serde_json::to_value(ws.update_entry(&id, patch).map_err(AppError::bad)?)?))
}

/// `GET /api/risks[?module=&severity=&status=]` — open first, then most severe.
pub async fn get_risks(s: Shared, Query(q): Params) -> ApiResult {
    let parsed = |key: &str| q.get(key).filter(|v| !v.is_empty());
    let filter = RiskFilter {
        module: parsed("module").cloned(),
        severity: parsed("severity")
            .map(|v| v.parse())
            .transpose()
            .map_err(|e: String| AppError::bad(anyhow::anyhow!(e)))?,
        status: parsed("status")
            .map(|v| v.parse())
            .transpose()
            .map_err(|e: String| AppError::bad(anyhow::anyhow!(e)))?,
    };
    Ok(Json(serde_json::to_value(ws(&s, &q)?.risks_filtered(&filter).map_err(AppError::bad)?)?))
}

#[derive(Deserialize)]
pub struct RiskUpdate {
    status: RiskStatus,
}

/// `PUT /api/risk?id=` — body: `{"status": "fixed"}`.
pub async fn put_risk(s: Shared, Query(q): Params, Json(update): Json<RiskUpdate>) -> ApiResult {
    let ws = ws(&s, &q)?;
    let id = id_param(&q)?;
    ws.risk(&id)?.ok_or_else(|| not_found("risk", &id))?;
    Ok(Json(serde_json::to_value(ws.set_risk_status(&id, update.status)?)?))
}

pub async fn delete_entry(s: Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let id = id_param(&q)?;
    ws.entry(&id)?.ok_or_else(|| not_found("entry", &id))?;
    let entry = ws.delete_entry(&id)?;
    Ok(Json(json!({ "deleted": entry.meta.id, "file": entry.file })))
}

/// `GET /api/layout` — the graph layout shared through the context repo (empty when there is none).
pub async fn get_layout(s: Shared, Query(q): Params) -> ApiResult {
    Ok(Json(serde_json::to_value(layout::load(&ws(&s, &q)?).map_err(AppError::bad)?)?))
}

#[derive(Deserialize)]
pub struct LayoutUpdate {
    positions: BTreeMap<String, Point>,
}

/// `PUT /api/layout?dir=LR` — body: `{"positions": {"back/fee": {"x": 0, "y": 0}}}`; replaces the
/// positions of that direction in `graph-layout.json`.
pub async fn put_layout(s: Shared, Query(q): Params, Json(update): Json<LayoutUpdate>) -> ApiResult {
    let ws = ws(&s, &q)?;
    let dir = q.get("dir").map(String::as_str).unwrap_or_default();
    Ok(Json(serde_json::to_value(layout::save(&ws, dir, &update.positions).map_err(AppError::bad)?)?))
}
