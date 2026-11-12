//! HTTP API + embedded web UI. The workspace is re-read on every request,
//! so edits made by agents show up on refresh. One server may serve several
//! projects; every endpoint takes an optional `?project=<name>`.

use crate::api_write;
use crate::autosync::Syncer;
use anyhow::{bail, Result};
use axum::extract::{Query, Request, State};
use axum::http::{header, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lorebard_core::brief::{self, BriefOptions};
use lorebard_core::registry::Registry;
use lorebard_core::{apilinks, coverage, deadcode, digest, graph, stats, usage, Workspace};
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

/// Header that every mutating request must carry (`X-Lore-Write: 1`), so other
/// pages open in the browser cannot post to the local server with a plain form.
pub const WRITE_HEADER: &str = "x-lore-write";

pub struct ServedProject {
    pub name: String,
    pub root: PathBuf,
}

pub struct AppState {
    /// The first one is the default.
    pub projects: Vec<ServedProject>,
    /// Auto-sync state, one per served project (same order).
    syncs: Vec<Arc<Syncer>>,
}

pub type Shared = State<Arc<AppState>>;
pub type Params = Query<HashMap<String, String>>;

pub struct AppError(pub StatusCode, pub anyhow::Error);

impl AppError {
    pub fn bad(e: impl Into<anyhow::Error>) -> Self {
        Self(StatusCode::BAD_REQUEST, e.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, format!("{:#}", self.1)).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, e.into())
    }
}

pub type ApiResult = Result<Json<Value>, AppError>;

/// Index of the project named by `?project=` (default: the first served one).
fn pick(s: &AppState, q: &HashMap<String, String>) -> Result<usize, AppError> {
    match q.get("project").filter(|p| !p.is_empty()) {
        Some(name) => s
            .projects
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| AppError(StatusCode::NOT_FOUND, anyhow::anyhow!("unknown project `{name}`"))),
        None => Ok(0),
    }
}

/// Opens the project named by `?project=` (default: the first served one).
pub fn ws(s: &AppState, q: &HashMap<String, String>) -> Result<Workspace, AppError> {
    Ok(Workspace::open(&s.projects[pick(s, q)?].root)?)
}

async fn list_projects(State(s): Shared) -> ApiResult {
    let list: Vec<Value> = s
        .projects
        .iter()
        .map(|p| match Workspace::open(&p.root) {
            Ok(ws) => json!({
                "name": p.name,
                "description": ws.manifest.project.description,
                "root": ws.root,
                "modules": ws.modules().map(|m| m.len()).unwrap_or(0),
                "entries": ws.entries().map(|e| e.len()).unwrap_or(0),
            }),
            Err(e) => json!({ "name": p.name, "root": p.root, "error": format!("{e:#}") }),
        })
        .collect();
    Ok(Json(json!(list)))
}

async fn project(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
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

async fn graph(State(s): Shared, Query(q): Params) -> ApiResult {
    Ok(Json(serde_json::to_value(graph::build(&ws(&s, &q)?)?)?))
}

async fn module(State(s): Shared, Query(q): Params) -> Result<Response, AppError> {
    let ws = ws(&s, &q)?;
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
    let ws = ws(&s, &q)?;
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
    let hits = ws(&s, &q)?.search(q.get("q").map(String::as_str).unwrap_or_default(), 50)?;
    Ok(Json(serde_json::to_value(hits)?))
}

async fn brief_md(State(s): Shared, Query(q): Params) -> ApiResult {
    let focus = q
        .get("module")
        .map(|m| m.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    let text = brief::render(&ws(&s, &q)?, &BriefOptions { focus, ..Default::default() })?;
    Ok(Json(json!({ "markdown": text })))
}

/// Rejects mutating requests without the write header.
async fn write_guard(req: Request, next: Next) -> Response {
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && req.headers().get(WRITE_HEADER).and_then(|v| v.to_str().ok()) != Some("1") {
        return (StatusCode::FORBIDDEN, "missing `X-Lore-Write: 1` header").into_response();
    }
    next.run(req).await
}

async fn stats(State(s): Shared, Query(q): Params) -> ApiResult {
    Ok(Json(serde_json::to_value(stats::build(&ws(&s, &q)?)?)?))
}

async fn sync_status(State(s): Shared, Query(q): Params) -> ApiResult {
    let i = pick(&s, &q)?;
    let st = tokio::task::spawn_blocking(move || s.syncs[i].status(&s.projects[i].root)).await?;
    Ok(Json(serde_json::to_value(st)?))
}

async fn sync_now(State(s): Shared, Query(q): Params) -> ApiResult {
    let i = pick(&s, &q)?;
    let st = tokio::task::spawn_blocking(move || s.syncs[i].pull(&s.projects[i].root)).await?;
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

/// Projects to serve: every registered one with `--all`, otherwise the resolved
/// project — or, when none resolves, all registered projects.
pub fn projects_to_serve(project: Option<&str>, all: bool) -> Result<Vec<ServedProject>> {
    let registered = || -> Result<Vec<ServedProject>> {
        let list: Vec<ServedProject> = Registry::load()?
            .projects
            .into_iter()
            .filter(|p| Workspace::open(&p.root).is_ok())
            .map(|p| ServedProject { name: p.name, root: p.root })
            .collect();
        if list.is_empty() {
            bail!("no registered projects — run `lore init` or `lore clone` first");
        }
        Ok(list)
    };
    if all {
        return registered();
    }
    match crate::context::resolve_root(project) {
        Ok(root) => {
            let ws = Workspace::open(&root)?;
            Ok(vec![ServedProject { name: ws.manifest.project.name, root: ws.root }])
        }
        Err(e) if project.is_none() => registered().map_err(|_| e),
        Err(e) => Err(e),
    }
}

pub async fn run(projects: Vec<ServedProject>, port: u16, open_browser: bool, sync_minutes: Option<u64>) -> Result<()> {
    let names: Vec<String> = projects.iter().map(|p| p.name.clone()).collect();
    let syncs: Vec<Arc<Syncer>> = projects
        .iter()
        .map(|p| {
            let sync = Syncer::new(sync_minutes);
            sync.spawn(p.root.clone());
            sync
        })
        .collect();
    let app = Router::new()
        .route("/api/projects", get(list_projects))
        .route("/api/project", get(project))
        .route("/api/graph", get(graph))
        .route("/api/module", get(module).put(api_write::put_module))
        .route("/api/entries", get(entries).post(api_write::post_entry))
        .route("/api/entry", get(api_write::get_entry).put(api_write::put_entry).delete(api_write::delete_entry))
        .route("/api/search", get(search))
        .route("/api/brief", get(brief_md))
        .route("/api/stats", get(stats))
        .route("/api/digest", get(week_digest))
        .route("/api/dead", get(dead))
        .route("/api/layout", get(api_write::get_layout).put(api_write::put_layout))
        .route("/api/risks", get(api_write::get_risks))
        .route("/api/risk", axum::routing::put(api_write::put_risk))
        .route("/api/usage", get(usage_report))
        .route("/api/coverage", get(commit_coverage))
        .route("/api/apilinks", get(apilinks))
        .route("/api/endpoints", get(endpoints))
        .route("/api/sync", get(sync_status).post(sync_now))
        .layer(middleware::from_fn(write_guard))
        .fallback(static_files)
        .with_state(Arc::new(AppState { projects, syncs }));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let url = format!("http://127.0.0.1:{port}");
    println!(
        "lore: serving {} at {url}  (Ctrl+C to stop)",
        names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
    );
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

/// Sessions with and without lore, from the local transcripts; slow enough to leave the async pool.
async fn usage_report(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let days = q.get("days").and_then(|d| d.parse().ok());
    let report =
        tokio::task::spawn_blocking(move || usage::report(&ws, &usage::claude_home(None)?, days, chrono::Utc::now()))
            .await??;
    Ok(Json(serde_json::to_value(report)?))
}

/// Unused code in the project's linked repos; reads the checkouts, so it runs off the async pool.
async fn dead(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let report = tokio::task::spawn_blocking(move || deadcode::analyze(&ws)).await??;
    Ok(Json(serde_json::to_value(report)?))
}

/// HTTP links between the project's repos; reads the checkouts, so it runs off the async pool.
async fn apilinks(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let report = tokio::task::spawn_blocking(move || apilinks::analyze(&ws)).await??;
    Ok(Json(serde_json::to_value(report)?))
}

/// Every server route with its parameters and callers; reads the checkouts like `apilinks`.
async fn endpoints(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let report = tokio::task::spawn_blocking(move || apilinks::endpoints(&ws)).await??;
    Ok(Json(serde_json::to_value(report)?))
}

/// The share of commits in the linked repos that the log covers; runs `git log`, so off the async pool.
async fn commit_coverage(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let days = q.get("days").and_then(|d| d.parse().ok());
    let report = tokio::task::spawn_blocking(move || coverage::commits(&ws, days, chrono::Utc::now())).await??;
    Ok(Json(serde_json::to_value(report)?))
}

/// `GET /api/digest[?week=YYYY-MM-DD]` — one week of the log; any day of the week names it.
async fn week_digest(State(s): Shared, Query(q): Params) -> ApiResult {
    let ws = ws(&s, &q)?;
    let day = q
        .get("week")
        .filter(|w| !w.is_empty())
        .map(|w| chrono::NaiveDate::parse_from_str(w, "%Y-%m-%d"))
        .transpose()
        .map_err(|_| AppError::bad(anyhow::anyhow!("`week` must be a date like 2026-11-02")))?;
    let report = tokio::task::spawn_blocking(move || digest::build(&ws, day)).await??;
    Ok(Json(serde_json::to_value(report)?))
}
