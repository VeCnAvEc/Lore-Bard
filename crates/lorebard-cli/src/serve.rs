//! HTTP API + embedded web UI. The workspace is re-read on every request,
//! so edits made by agents show up on refresh.

use anyhow::Result;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lorebard_core::brief::{self, BriefOptions};
use crate::autosync::Syncer;
use lorebard_core::{graph, stats, Workspace};
use rust_embed::RustEmbed;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

const NO_UI: &str = "<!doctype html><title>lore</title><body style=\"font-family:system-ui;padding:2rem\">\
<h1>lore API is running</h1><p>The web UI is not built into this binary. Run <code>npm install &amp;&amp; npm run build</code> \
in <code>web/</code> and rebuild, or use <code>npm run dev</code>.</p><p>API: <a href=\"/api/graph\">/api/graph</a></p>";

struct AppState {
    root: PathBuf,
    sync: Arc<Syncer>,
}

type Shared = State<Arc<AppState>>;
type Params = Query<HashMap<String, String>>;

struct AppError(anyhow::Error);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, format!("{:#}", self.0)).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

type ApiResult = Result<Json<Value>, AppError>;

fn ws(s: &AppState) -> Result<Workspace> {
    Workspace::open(&s.root)
}

async fn project(State(s): Shared) -> ApiResult {
    let ws = ws(&s)?;
    let repos: Vec<Value> = ws
        .manifest
        .repos
        .iter()
        .map(|r| {
            let mut v = serde_json::to_value(r).unwrap();
            v["local_path"] = json!(ws.repo_path(&r.name));
            v
        })
        .collect();
    Ok(Json(json!({
        "name": ws.manifest.project.name,
        "description": ws.manifest.project.description,
        "root": ws.root,
        "repos": repos,
    })))
}

async fn graph(State(s): Shared) -> ApiResult {
    Ok(Json(serde_json::to_value(graph::build(&ws(&s)?)?)?))
}

async fn module(State(s): Shared, Query(q): Params) -> Result<Response, AppError> {
    let ws = ws(&s)?;
    let id = q.get("id").map(String::as_str).unwrap_or_default();
    match ws.module(id)? {
        Some(m) => {
            let entries = ws.entries_for(&m.meta.id)?;
            Ok(Json(json!({ "module": m, "entries": entries })).into_response())
        }
        None => Ok((StatusCode::NOT_FOUND, format!("no module `{id}`")).into_response()),
    }
}

async fn entries(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s)?;
    let mut list = match q.get("module").filter(|m| !m.is_empty()) {
        Some(m) => ws.entries_for(m)?,
        None => ws.entries()?,
    };
    if let Some(limit) = q.get("limit").and_then(|l| l.parse().ok()) {
        list.truncate(limit);
    }
    Ok(Json(serde_json::to_value(list)?))
}

async fn search(State(s): Shared, Query(q): Params) -> ApiResult {
    let hits = ws(&s)?.search(q.get("q").map(String::as_str).unwrap_or_default(), 50)?;
    Ok(Json(serde_json::to_value(hits)?))
}

async fn brief_md(State(s): Shared, Query(q): Params) -> ApiResult {
    let focus = q
        .get("module")
        .map(|m| m.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    let text = brief::render(&ws(&s)?, &BriefOptions { focus, ..Default::default() })?;
    Ok(Json(json!({ "markdown": text })))
}

async fn stats(State(s): Shared) -> ApiResult {
    Ok(Json(serde_json::to_value(stats::build(&ws(&s)?)?)?))
}

async fn sync_status(State(s): Shared) -> ApiResult {
    let st = tokio::task::spawn_blocking(move || s.sync.status(&s.root)).await?;
    Ok(Json(serde_json::to_value(st)?))
}

async fn sync_now(State(s): Shared) -> ApiResult {
    let st = tokio::task::spawn_blocking(move || s.sync.pull(&s.root)).await?;
    Ok(Json(serde_json::to_value(st)?))
}

async fn static_files(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = Assets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        return ([(header::CONTENT_TYPE, mime.as_ref().to_string())], file.data).into_response();
    }
    match Assets::get("index.html") {
        Some(index) => Html(index.data).into_response(),
        None => Html(NO_UI).into_response(),
    }
}

pub async fn run(root: PathBuf, port: u16, open_browser: bool, sync_minutes: Option<u64>) -> Result<()> {
    let name = Workspace::open(&root)?.manifest.project.name;
    let sync = Syncer::new(sync_minutes);
    sync.spawn(root.clone());
    let app = Router::new()
        .route("/api/project", get(project))
        .route("/api/graph", get(graph))
        .route("/api/module", get(module))
        .route("/api/entries", get(entries))
        .route("/api/search", get(search))
        .route("/api/brief", get(brief_md))
        .route("/api/stats", get(stats))
        .route("/api/sync", get(sync_status).post(sync_now))
        .fallback(static_files)
        .with_state(Arc::new(AppState { root, sync }));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let url = format!("http://127.0.0.1:{port}");
    println!("lore: serving `{name}` at {url}  (Ctrl+C to stop)");
    if let Some(m) = sync_minutes.filter(|m| *m > 0) {
        println!("lore: auto-sync every {m} min (pull only)");
    }
    if open_browser {
        open_url(&url);
    }
    axum::serve(listener, app).await?;
    Ok(())
}

fn open_url(url: &str) {
    let result = if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(e) = result {
        eprintln!("lore: could not open browser: {e}");
    }
}
