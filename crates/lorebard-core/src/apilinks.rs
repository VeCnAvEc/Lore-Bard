//! HTTP dependencies between repos, which imports can't show: a frontend calls a backend by URL.
//!
//! * **Routes** come from NestJS decorators: `@Controller` + `@Get`/`@Post`/…, `setGlobalPrefix` and
//!   URI versioning.
//! * **Client calls** come from JS/TS: axios instances (`axios.create`, `x: AxiosInstance`), plain
//!   `axios`, `fetch`, and receivers that merely look like an HTTP client when the URL has a `/`.
//!   `${…}` in a URL is one wildcard segment.
//! * **Matching** compares the method and the segments. The base URL usually comes from the
//!   environment, so a call whose prefix is unknown is matched against the path without the global
//!   prefix and version.
//!
//! The result is a set of leads, not a proof. A route with no client may be called by something
//! outside the linked repos; routes that exist for outsiders (webhooks, public pages, health checks)
//! say so in `external`, because no scan of our own clients can show them unused.

use crate::apiparams::{self, Dtos, Params};
use crate::deadcode::{is_ident, keyword_at, line_of, source_files, strip_comments, Owners};
use crate::Workspace;
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Stands for a `${…}` (or any other unknown part) inside a URL pattern.
const WILD: char = '\u{1}';
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const ROUTE_DECORATORS: &[&str] = &["Get", "Post", "Put", "Patch", "Delete", "Head", "Options", "All"];
const PUBLIC_DECORATORS: &[&str] = &["Public", "AllowAnonymous", "SkipAuth", "Unauthenticated", "NoAuth"];
const INFRA_PATHS: &[&str] = &["health", "healthz", "ready", "readyz", "liveness", "readiness", "metrics", "ping"];
const STATIC_EXT: &[&str] =
    &["json", "svg", "png", "jpg", "jpeg", "gif", "webp", "ico", "css", "js", "map", "txt", "woff", "woff2", "pdf"];

#[derive(Debug, Clone, Serialize)]
pub struct ApiRepo {
    pub name: String,
    pub routes: usize,
    pub calls: usize,
    /// Why the repo was not analysed.
    pub skipped: Option<String>,
}

/// One client call resolved to one route.
#[derive(Debug, Clone, Serialize)]
pub struct ApiLink {
    pub client_repo: String,
    pub client_module: Option<String>,
    pub server_repo: String,
    pub server_module: Option<String>,
    pub method: String,
    /// The route as the server declares it, with its global prefix.
    pub path: String,
    /// The URL as the client writes it, `:param` for `${…}`.
    pub call: String,
    pub file: String,
    pub abs: String,
    pub line: usize,
    pub route_file: String,
    pub route_line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnusedEndpoint {
    pub repo: String,
    pub module: Option<String>,
    pub method: String,
    pub path: String,
    pub handler: String,
    pub file: String,
    pub abs: String,
    pub line: usize,
    /// Why this route may serve callers outside the linked repos: `webhook`, `public`, `infra`,
    /// `dev`, `ops` (one-shot backfills run by hand). `None` means nothing but the linked clients
    /// should be calling it.
    pub external: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnmatchedCall {
    pub repo: String,
    pub module: Option<String>,
    pub method: String,
    pub path: String,
    pub file: String,
    pub abs: String,
    pub line: usize,
    /// `path`: no such route. `method`: the path exists with other methods, see `allowed`.
    /// `dynamic`: the URL isn't known statically.
    pub reason: String,
    pub allowed: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct ApiReport {
    pub repos: Vec<ApiRepo>,
    pub routes: usize,
    pub calls: usize,
    /// Calls resolved to at least one route.
    pub matched: usize,
    /// Calls to third parties or static files: another host, an asset, or made by a backend.
    pub external_calls: usize,
    pub links: Vec<ApiLink>,
    pub unused: Vec<UnusedEndpoint>,
    pub unmatched: Vec<UnmatchedCall>,
    /// Why `unused` is empty on purpose: without every client, no route can be called unused.
    pub unused_note: Option<String>,
}

impl ApiReport {
    /// Distinct client module → server module pairs with the number of links, for `depends_on`.
    pub fn module_edges(&self) -> BTreeMap<(String, String), usize> {
        let mut out = BTreeMap::new();
        for l in &self.links {
            if let (Some(c), Some(s)) = (&l.client_module, &l.server_module) {
                *out.entry((c.clone(), s.clone())).or_default() += 1;
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Lit(String),
    Param,
    /// `*`: the rest of the path, routes only.
    Tail,
}

#[derive(Debug, Clone)]
struct Route {
    method: String,
    /// With the global prefix and version.
    full: Vec<Seg>,
    /// Controller and method paths only.
    bare: Vec<Seg>,
    path: String,
    handler: String,
    file: String,
    line: usize,
    external: Option<String>,
    params: Params,
}

/// What is known about the part of a URL an HTTP client adds on its own.
#[derive(Debug, Clone, Default, PartialEq)]
struct Base {
    /// `None`: it comes from the environment.
    prefix: Option<Vec<Seg>>,
    /// The URL names a host other than localhost, which may be someone else's API.
    foreign: bool,
}

#[derive(Debug, Clone)]
struct Call {
    method: String,
    /// `None` when the URL can't be read statically.
    segs: Option<Vec<Seg>>,
    base: Base,
    file: String,
    line: usize,
    /// Plain files and pages on our own host, not API calls.
    is_static: bool,
}

#[derive(Debug, Default)]
struct Scanned {
    routes: Vec<Route>,
    calls: Vec<Call>,
}

/// One linked repo, scanned: its name, module owners, absolute root and what was found in it.
type ScannedRepo = (String, Owners, String, Scanned);

/// Scans every repo linked on this machine; the names of the ones that are not come last.
fn scan_workspace(ws: &Workspace) -> Result<(Vec<ApiRepo>, Vec<ScannedRepo>, Vec<String>)> {
    let modules = ws.modules()?;
    let (mut summary, mut repos, mut unlinked) = (Vec::new(), Vec::new(), Vec::new());
    for repo in &ws.manifest.repos {
        let Some(root) = ws.repo_path(&repo.name).and_then(|p| dunce::canonicalize(p).ok()) else {
            summary.push(ApiRepo {
                name: repo.name.clone(),
                routes: 0,
                calls: 0,
                skipped: Some("нет локального пути".into()),
            });
            unlinked.push(repo.name.clone());
            continue;
        };
        let scanned = scan_repo(&root);
        summary.push(ApiRepo {
            name: repo.name.clone(),
            routes: scanned.routes.len(),
            calls: scanned.calls.len(),
            skipped: None,
        });
        let abs = root.to_string_lossy().replace('\\', "/");
        repos.push((repo.name.clone(), Owners::new(&modules, &repo.name, &root), abs, scanned));
    }
    Ok((summary, repos, unlinked))
}

/// A client call that reaches an endpoint.
#[derive(Debug, Clone, Serialize)]
pub struct Caller {
    pub repo: String,
    pub module: Option<String>,
    /// The URL as the client writes it.
    pub call: String,
    pub file: String,
    pub abs: String,
    pub line: usize,
}

/// A server route with what its handler reads from the request and who calls it.
#[derive(Debug, Clone, Serialize)]
pub struct Endpoint {
    pub repo: String,
    pub module: Option<String>,
    pub method: String,
    pub path: String,
    pub handler: String,
    pub file: String,
    pub abs: String,
    pub line: usize,
    /// See [`UnusedEndpoint::external`].
    pub external: Option<String>,
    pub params: Params,
    pub callers: Vec<Caller>,
}

#[derive(Debug, Default, Serialize)]
pub struct EndpointsReport {
    pub repos: Vec<ApiRepo>,
    pub endpoints: Vec<Endpoint>,
    /// Why `callers` may be incomplete.
    pub callers_note: Option<String>,
}

/// Every route of the linked repos, in repo, path and method order.
pub fn endpoints(ws: &Workspace) -> Result<EndpointsReport> {
    let (summary, repos, unlinked) = scan_workspace(ws)?;
    let parts: Vec<(&str, &Scanned)> = repos.iter().map(|(n, _, _, s)| (n.as_str(), s)).collect();
    let linked = link(&parts);
    let side = |repo: &str| repos.iter().find(|r| r.0 == repo);
    let mut callers: HashMap<*const Route, Vec<Caller>> = HashMap::new();
    for (repo, c, r, shown) in linked.links {
        let Some((_, owners, root, _)) = side(repo) else { continue };
        callers.entry(r.1).or_default().push(Caller {
            repo: repo.to_string(),
            module: owners.owner(&c.file),
            call: shown,
            abs: format!("{root}/{}", c.file),
            file: c.file.clone(),
            line: c.line,
        });
    }
    let mut out = EndpointsReport { repos: summary, ..Default::default() };
    for (repo, owners, root, scanned) in &repos {
        for r in &scanned.routes {
            out.endpoints.push(Endpoint {
                repo: repo.clone(),
                module: owners.owner(&r.file),
                method: r.method.clone(),
                path: r.path.clone(),
                handler: r.handler.clone(),
                abs: format!("{root}/{}", r.file),
                file: r.file.clone(),
                line: r.line,
                external: r.external.clone(),
                params: r.params.clone(),
                callers: callers.remove(&(r as *const Route)).unwrap_or_default(),
            });
        }
    }
    out.endpoints.sort_by(|a, b| (&a.repo, &a.path, &a.method, a.line).cmp(&(&b.repo, &b.path, &b.method, b.line)));
    if !unlinked.is_empty() {
        out.callers_note = Some(format!("callers may be missing: {} not linked on this machine", unlinked.join(", ")));
    }
    Ok(out)
}

pub fn analyze(ws: &Workspace) -> Result<ApiReport> {
    let (summary, repos, unlinked) = scan_workspace(ws)?;
    let mut report = ApiReport { repos: summary, ..Default::default() };

    let side = |repo: &str| repos.iter().find(|r| r.0 == repo);
    let parts: Vec<(&str, &Scanned)> = repos.iter().map(|(n, _, _, s)| (n.as_str(), s)).collect();
    let linked = link(&parts);
    report.routes = parts.iter().map(|(_, s)| s.routes.len()).sum();
    report.calls = linked.calls;
    report.matched = linked.matched;
    report.external_calls = linked.external;
    for (repo, c, r, shown) in linked.links {
        let (Some((_, owners, root, _)), Some((_, s_owners, ..))) = (side(repo), side(r.0)) else { continue };
        report.links.push(ApiLink {
            client_repo: repo.to_string(),
            client_module: owners.owner(&c.file),
            server_repo: r.0.to_string(),
            server_module: s_owners.owner(&r.1.file),
            method: r.1.method.clone(),
            path: r.1.path.clone(),
            call: shown,
            abs: format!("{root}/{}", c.file),
            file: c.file.clone(),
            line: c.line,
            route_file: r.1.file.clone(),
            route_line: r.1.line,
        });
    }
    for (repo, c, shown, reason, allowed) in linked.unmatched {
        let Some((_, owners, root, _)) = side(repo) else { continue };
        report.unmatched.push(UnmatchedCall {
            repo: repo.to_string(),
            module: owners.owner(&c.file),
            method: c.method.clone(),
            path: shown,
            abs: format!("{root}/{}", c.file),
            file: c.file.clone(),
            line: c.line,
            reason: reason.to_string(),
            allowed,
        });
    }
    if !unlinked.is_empty() {
        report.unused_note =
            Some(format!("unused endpoints are not computed: {} not linked on this machine", unlinked.join(", ")));
    } else if report.calls == 0 {
        report.unused_note = Some("unused endpoints are not computed: no client calls found".into());
    } else {
        for (repo, r) in linked.unused {
            let Some((_, owners, root, _)) = side(repo) else { continue };
            report.unused.push(UnusedEndpoint {
                repo: repo.to_string(),
                module: owners.owner(&r.file),
                method: r.method.clone(),
                path: r.path.clone(),
                handler: r.handler.clone(),
                abs: format!("{root}/{}", r.file),
                file: r.file.clone(),
                line: r.line,
                external: r.external.clone(),
            });
        }
    }
    Ok(report)
}

type RouteRef<'a> = (&'a str, &'a Route);

#[derive(Default)]
struct Linked<'a> {
    calls: usize,
    matched: usize,
    external: usize,
    links: Vec<(&'a str, &'a Call, RouteRef<'a>, String)>,
    unused: Vec<RouteRef<'a>>,
    unmatched: Vec<(&'a str, &'a Call, String, &'static str, Vec<String>)>,
}

/// Resolves every call of every repo against the routes of the other repos. A backend's own calls
/// go to third parties, so they can't land on its own routes and are not "unmatched" when they miss.
fn link<'a>(repos: &[(&'a str, &'a Scanned)]) -> Linked<'a> {
    let routes: Vec<RouteRef<'a>> = repos.iter().flat_map(|(n, s)| s.routes.iter().map(move |r| (*n, r))).collect();
    let mut out = Linked::default();
    let mut used: HashSet<*const Route> = HashSet::new();
    for (repo, scanned) in repos {
        let is_server = !scanned.routes.is_empty();
        for c in &scanned.calls {
            out.calls += 1;
            let Some(segs) = &c.segs else {
                if is_server {
                    out.external += 1;
                } else {
                    out.unmatched.push((repo, c, "?".into(), "dynamic", vec![]));
                }
                continue;
            };
            let shown = show_call(&c.base, segs);
            let others = || routes.iter().filter(|(n, _)| n != repo);
            let same_method = |r: &Route| r.method == "ALL" || r.method == c.method;
            let best = resolve(c, segs, others().copied().filter(|(_, r)| same_method(r)));
            if best.is_empty() {
                if c.base.foreign || c.is_static || is_server {
                    out.external += 1;
                    continue;
                }
                let any = resolve(c, segs, others().copied());
                let allowed: BTreeSet<String> = any.iter().map(|(_, r)| r.method.clone()).collect();
                let reason = if allowed.is_empty() { "path" } else { "method" };
                out.unmatched.push((repo, c, shown, reason, allowed.into_iter().collect()));
                continue;
            }
            out.matched += 1;
            for r in best {
                used.insert(r.1);
                out.links.push((repo, c, r, shown.clone()));
            }
        }
    }
    out.unused = routes.into_iter().filter(|(_, r)| !used.contains(&(*r as *const Route))).collect();
    out
}

/// The routes a call most likely reaches: the best-scoring ones, all of them when tied.
fn resolve<'a>(c: &Call, segs: &[Seg], routes: impl Iterator<Item = RouteRef<'a>>) -> Vec<RouteRef<'a>> {
    let routes: Vec<RouteRef<'a>> = routes.collect();
    let full: Vec<Seg> = c.base.prefix.iter().flatten().chain(segs).cloned().collect();
    let best_of = |score: &dyn Fn(&Route) -> Option<u32>| {
        let scored: Vec<(u32, RouteRef<'a>)> = routes.iter().filter_map(|r| score(r.1).map(|s| (s, *r))).collect();
        let top = scored.iter().map(|(s, _)| *s).max();
        scored.into_iter().filter(|(s, _)| Some(*s) == top).map(|(_, r)| r).collect::<Vec<_>>()
    };
    let exact = best_of(&|r| score(&full, &r.full));
    if !exact.is_empty() || c.base.foreign {
        return exact;
    }
    // The prefix is unknown, or a proxy rewrites it: only the part the controller declares is left.
    best_of(&|r| score(segs, &r.bare))
}

/// How well a client path fits a route, `None` when it doesn't. Literals on both sides count most,
/// so `accounts/summary` picks that route over `accounts/:id`, and `accounts/${id}` picks `:id`.
fn score(call: &[Seg], route: &[Seg]) -> Option<u32> {
    let mut total = 0;
    for (i, r) in route.iter().enumerate() {
        if *r == Seg::Tail {
            return Some(total);
        }
        total += match (call.get(i)?, r) {
            (Seg::Lit(a), Seg::Lit(b)) if a.eq_ignore_ascii_case(b) => 3,
            (Seg::Lit(_), Seg::Lit(_)) => return None,
            (Seg::Param, Seg::Param) => 2,
            _ => 1,
        };
    }
    (call.len() == route.len()).then_some(total)
}

fn show_segs(segs: &[Seg]) -> String {
    let parts: Vec<&str> = segs
        .iter()
        .map(|s| match s {
            Seg::Lit(l) => l.as_str(),
            Seg::Param => ":param",
            Seg::Tail => "*",
        })
        .collect();
    format!("/{}", parts.join("/"))
}

fn show_call(base: &Base, segs: &[Seg]) -> String {
    let full: Vec<Seg> = base.prefix.iter().flatten().chain(segs).cloned().collect();
    show_segs(&full)
}

// ---- scanning ------------------------------------------------------------------------------

fn scan_repo(root: &Path) -> Scanned {
    let files: Vec<(String, String)> = source_files(root)
        .into_iter()
        .filter_map(|f| std::fs::read_to_string(root.join(&f)).ok().map(|t| (f, strip_comments(&t))))
        .collect();
    scan_files(&files)
}

/// Routes and client calls of one repo; `files` are (path, code without comments).
fn scan_files(files: &[(String, String)]) -> Scanned {
    let cfg = NestConfig::from_files(files);
    let consts: Vec<HashMap<String, String>> = files.iter().map(|(_, c)| file_consts(c)).collect();
    let locals: Vec<HashMap<String, Base>> =
        files.iter().zip(&consts).map(|((_, c), k)| file_instances(c, k)).collect();
    // Instances are imported under the same name almost always, so names are shared across the repo.
    let mut shared: HashMap<&str, &Base> = HashMap::new();
    for (name, base) in locals.iter().flatten() {
        let slot = shared.entry(name).or_insert(base);
        if slot.prefix.is_none() {
            *slot = base;
        }
    }
    let mut out = Scanned::default();
    let dtos = Dtos::new(files);
    for (i, (file, code)) in files.iter().enumerate() {
        if code.contains("@Controller") {
            out.routes.extend(parse_routes(file, code, &cfg, &consts[i], &dtos, i));
        }
        let known = |name: &str| locals[i].get(name).or_else(|| shared.get(name).copied());
        out.calls.extend(parse_calls(file, code, &known, &consts[i]));
    }
    out
}

// ---- small JS reading helpers (byte offsets of ASCII delimiters are always char boundaries) ----

/// `i` is at a quote; returns the offset after the closing one.
pub(crate) fn skip_str(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            b'\n' if q != b'`' => return j,
            b'$' if q == b'`' && b.get(j + 1) == Some(&b'{') => j = close(b, j + 1) + 1,
            _ => j += 1,
        }
    }
    b.len()
}

/// `i` is at an opening bracket; returns the offset of its pair, or the end of the text.
pub(crate) fn close(b: &[u8], i: usize) -> usize {
    let mut depth = 0;
    let mut j = i;
    while j < b.len() {
        match b[j] {
            b'\'' | b'"' | b'`' => {
                j = skip_str(b, j);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
        j += 1;
    }
    b.len()
}

pub(crate) fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

pub(crate) fn ident_at(s: &str, i: usize) -> &str {
    let rest = &s[i..];
    &rest[..rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len())]
}

/// The identifier ending right before `i`.
fn ident_before(s: &str, i: usize) -> &str {
    let head = &s[..i];
    &head[head.rfind(|c: char| !is_ident(c)).map_or(0, |p| p + 1)..]
}

/// The value of a top-level `key: value` in an object literal or an argument list.
fn field<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let b = obj.as_bytes();
    let (mut i, mut depth) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_str(b, i);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if depth <= 1 && b[i..].starts_with(key.as_bytes()) => {
                let before = i.checked_sub(1).map(|p| b[p] as char);
                let colon = skip_ws(b, i + key.len());
                if !before.is_some_and(is_ident) && b.get(colon) == Some(&b':') {
                    let start = colon + 1;
                    let (mut j, mut d) = (start, 0);
                    while j < b.len() {
                        match b[j] {
                            b'\'' | b'"' | b'`' => {
                                j = skip_str(b, j);
                                continue;
                            }
                            b'(' | b'[' | b'{' => d += 1,
                            b')' | b']' | b'}' if d == 0 => break,
                            b')' | b']' | b'}' => d -= 1,
                            b',' if d == 0 => break,
                            _ => {}
                        }
                        j += 1;
                    }
                    return Some(&obj[start..j.min(b.len())]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Every plain string in `s`, at any depth.
pub(crate) fn literals(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if matches!(b[i], b'\'' | b'"' | b'`') {
            let end = skip_str(b, i);
            if end >= i + 2 && b[end - 1] == b[i] {
                out.push(s[i + 1..end - 1].to_string());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// Top-level `const NAME = 'value'` strings of a file; `${…}` stays as a wildcard.
fn file_consts(code: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for i in keyword_at(code, "const") {
        let b = code.as_bytes();
        let start = skip_ws(b, i + 5);
        let name = ident_at(code, start);
        if name.is_empty() {
            continue;
        }
        let mut j = skip_ws(b, start + name.len());
        if b.get(j) == Some(&b':') {
            let Some(eq) = code[j..].find('=') else { continue };
            j += eq;
        }
        if b.get(j) != Some(&b'=') {
            continue;
        }
        j = skip_ws(b, j + 1);
        if !matches!(b.get(j), Some(b'\'' | b'"' | b'`')) {
            continue;
        }
        let end = skip_str(b, j);
        if let Some(v) = url_expr(&code[j..end], &out) {
            out.insert(name.to_string(), v);
        }
    }
    out
}

/// Reads a URL expression into a pattern: strings, templates and `+`. Unknown parts become [`WILD`];
/// `None` when it is something else altogether (a ternary, a `||`).
fn url_expr(s: &str, consts: &HashMap<String, String>) -> Option<String> {
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    loop {
        i = skip_ws(b, i);
        match *b.get(i)? {
            q @ (b'\'' | b'"') => {
                let end = skip_str(b, i);
                if end < i + 2 || b[end - 1] != q {
                    return None;
                }
                out.push_str(&s[i + 1..end - 1]);
                i = end;
            }
            b'`' => {
                let end = skip_str(b, i);
                template(&s[i + 1..end.saturating_sub(1).max(i + 1)], consts, &mut out);
                i = end;
            }
            b'(' => {
                out.push(WILD);
                i = close(b, i) + 1;
            }
            c if is_ident(c as char) => {
                let start = i;
                while i < b.len() && (is_ident(b[i] as char) || b[i] == b'.') {
                    i += 1;
                }
                match consts.get(&s[start..i]) {
                    Some(v) => out.push_str(v),
                    None => out.push(WILD),
                }
                if matches!(b.get(i), Some(b'(' | b'[')) {
                    i = close(b, i) + 1;
                }
            }
            _ => return None,
        }
        i = skip_ws(b, i);
        match b.get(i) {
            None | Some(b',') => return Some(out),
            Some(b'+') => i += 1,
            _ => return None,
        }
    }
}

/// `body` is a template literal without its backticks.
fn template(body: &str, consts: &HashMap<String, String>, out: &mut String) {
    let b = body.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'$' if b.get(i + 1) == Some(&b'{') => {
                out.push_str(&body[start..i]);
                let end = close(b, i + 1);
                match consts.get(body[i + 2..end.min(b.len())].trim()) {
                    Some(v) => out.push_str(v),
                    None => out.push(WILD),
                }
                i = end + 1;
                start = i.min(b.len());
            }
            _ => i += 1,
        }
    }
    out.push_str(&body[start.min(body.len())..]);
}

struct Url {
    /// `None` when the URL has no host, or the host is an expression.
    host: Option<String>,
    segs: Vec<Seg>,
    /// The URL starts with an expression: `${base}/x`.
    leading_base: bool,
}

fn parse_url(raw: &str) -> Url {
    let (mut host, mut path) = (None, raw);
    if let Some(rest) = raw.strip_prefix("https://").or_else(|| raw.strip_prefix("http://")) {
        let (h, p) = rest.split_once('/').unwrap_or((rest, ""));
        host = Some(h.split(['?', '#']).next().unwrap_or(h).to_string()).filter(|h| !h.contains(WILD));
        path = p;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // `${base}/x` and `${base}x` (a base ending in a slash) replace the client's own base.
    let mut leading_base = false;
    if host.is_none() && parts.first().is_some_and(|p| p.starts_with(WILD)) {
        let rest = parts[0].trim_start_matches(WILD);
        if !rest.is_empty() && !rest.contains(WILD) {
            parts[0] = rest;
            leading_base = true;
        } else if rest.is_empty() && parts.len() > 1 {
            parts.remove(0);
            leading_base = true;
        }
    }
    let last = parts.len().saturating_sub(1);
    let segs = parts
        .iter()
        .enumerate()
        .map(|(i, p)| match p.find(WILD) {
            None => Seg::Lit((*p).to_string()),
            // `orders${query}`: a trailing expression is nearly always the query string.
            Some(at) if at > 0 && i == last => Seg::Lit(p[..at].to_string()),
            Some(_) => Seg::Param,
        })
        .collect();
    Url { host, segs, leading_base }
}

fn is_foreign(host: Option<&str>) -> bool {
    host.is_some_and(|h| {
        let name = h.split(':').next().unwrap_or(h);
        !matches!(name, "localhost" | "127.0.0.1" | "0.0.0.0")
    })
}

// ---- NestJS ---------------------------------------------------------------------------------

#[derive(Debug, Default)]
struct NestConfig {
    prefix: String,
    /// Paths `setGlobalPrefix` leaves out.
    exclude: Vec<String>,
    uri_versioning: bool,
    version_prefix: String,
    default_version: Vec<String>,
}

impl NestConfig {
    fn from_files(files: &[(String, String)]) -> Self {
        let mut cfg = Self { version_prefix: "v".into(), ..Default::default() };
        let empty = HashMap::new();
        for (_, code) in files {
            let b = code.as_bytes();
            for (i, kw) in code.match_indices("setGlobalPrefix(") {
                let args = &code[i + kw.len()..close(b, i + kw.len() - 1).min(b.len())];
                if let Some(p) = url_expr(args, &empty).filter(|p| !p.contains(WILD)) {
                    cfg.prefix = p;
                }
                if let Some(ex) = field(args, "exclude") {
                    cfg.exclude = literals(ex).iter().map(|p| clean_path(p)).collect();
                }
            }
            for (i, kw) in code.match_indices("enableVersioning(") {
                let args = &code[i + kw.len()..close(b, i + kw.len() - 1).min(b.len())];
                // URI is Nest's default type.
                if field(args, "type").is_none_or(|t| t.contains("URI")) {
                    cfg.uri_versioning = true;
                    cfg.default_version = field(args, "defaultVersion").map(literals).unwrap_or_default();
                    match field(args, "prefix").map(str::trim) {
                        Some("false") => cfg.version_prefix.clear(),
                        Some(p) => cfg.version_prefix = literals(p).pop().unwrap_or_else(|| "v".into()),
                        None => {}
                    }
                }
            }
        }
        cfg
    }
}

fn clean_path(p: &str) -> String {
    p.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

pub(crate) struct Decorator<'a> {
    pub(crate) name: &'a str,
    pub(crate) args: &'a str,
    pub(crate) pos: usize,
}

/// Runs of adjacent decorators, each with the offset of what they decorate.
pub(crate) fn decorator_stacks(code: &str) -> Vec<(Vec<Decorator<'_>>, usize)> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => i = skip_str(b, i),
            b'@' if !code[..i].chars().next_back().is_some_and(is_ident) => {
                let mut stack = Vec::new();
                while b.get(i) == Some(&b'@') {
                    let name = ident_at(code, i + 1);
                    let pos = i;
                    i = skip_ws(b, i + 1 + name.len());
                    let mut args = "";
                    if b.get(i) == Some(&b'(') {
                        let end = close(b, i);
                        args = &code[i + 1..end.min(b.len())];
                        i = (end + 1).min(b.len());
                    }
                    stack.push(Decorator { name, args, pos });
                    i = skip_ws(b, i);
                }
                out.push((stack, i));
            }
            _ => i += 1,
        }
    }
    out
}

/// `export default abstract class X` → `X`; `public async run(` → `run`, with the offset after it.
fn target_name(code: &str, mut i: usize) -> (bool, &str, usize) {
    let b = code.as_bytes();
    loop {
        i = skip_ws(b, i);
        let word = ident_at(code, i);
        match word {
            "export" | "default" | "abstract" | "public" | "private" | "protected" | "async" | "static" => {
                i += word.len();
            }
            "class" => return (true, ident_at(code, skip_ws(b, i + 5)), i),
            _ => return (false, word, i + word.len()),
        }
    }
}

/// `'a'`, `['a', 'b']`, nothing (→ one empty path), a known constant or something else (→ `:dynamic`).
fn paths_arg(args: &str, consts: &HashMap<String, String>) -> Vec<String> {
    let args = args.trim();
    if args.is_empty() {
        return vec![String::new()];
    }
    if args.starts_with('[') {
        return literals(args);
    }
    match url_expr(args, consts) {
        Some(p) => vec![p.replace(WILD, ":dynamic")],
        None => vec![":dynamic".into()],
    }
}

/// `a/:id?` is two routes.
fn expand_optional(path: &str) -> Vec<String> {
    match path.strip_suffix('?') {
        Some(head) if head.rsplit('/').next().is_some_and(|l| l.starts_with(':')) => {
            let parent = head.rsplit_once('/').map_or("", |(p, _)| p);
            vec![parent.to_string(), head.to_string()]
        }
        _ => vec![path.to_string()],
    }
}

fn route_segs(path: &str) -> Vec<Seg> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.starts_with('*') || s.contains("(*)") || s == "(.*)" {
                Seg::Tail
            } else if s.starts_with(':') {
                Seg::Param
            } else {
                Seg::Lit(s.to_string())
            }
        })
        .collect()
}

/// Why a route exists for callers outside the linked repos, if it does.
fn external_reason(bare: &[Seg], class: &str, public: bool, guards: &str) -> Option<String> {
    let lits: Vec<String> = bare
        .iter()
        .filter_map(|s| match s {
            Seg::Lit(l) => Some(l.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let first = lits.first().map(String::as_str).unwrap_or("");
    let hook_seg = |l: &String| l.contains("webhook") || matches!(l.as_str(), "callback" | "callbacks" | "ipn");
    let guards = guards.to_ascii_lowercase();
    // `admin/webhooks` is an admin page about webhooks, its callers are in the repos.
    let hook = first != "admin"
        && (lits.iter().any(hook_seg) || class.to_ascii_lowercase().contains("webhook") || guards.contains("webhook"));
    if hook {
        Some("webhook".into())
    } else if lits.iter().any(|l| l.contains("backfill")) {
        Some("ops".into())
    } else if INFRA_PATHS.contains(&first) {
        Some("infra".into())
    } else if guards.contains("nonproduction") || guards.contains("devonly") {
        Some("dev".into())
    } else if public || first == "public" {
        Some("public".into())
    } else {
        None
    }
}

fn parse_routes(
    file: &str,
    code: &str,
    cfg: &NestConfig,
    consts: &HashMap<String, String>,
    dtos: &Dtos,
    index: usize,
) -> Vec<Route> {
    struct Ctrl {
        class: String,
        paths: Vec<String>,
        version: Option<Vec<String>>,
        public: bool,
        guards: String,
    }
    let guards_of = |stack: &[Decorator]| -> String {
        stack.iter().filter(|d| d.name == "UseGuards").map(|d| d.args).collect::<Vec<_>>().join(",")
    };
    let is_public = |stack: &[Decorator]| stack.iter().any(|d| PUBLIC_DECORATORS.contains(&d.name));
    let mut out = Vec::new();
    let mut ctrl: Option<Ctrl> = None;
    for (stack, target) in decorator_stacks(code) {
        let (is_class, name, name_end) = target_name(code, target);
        if is_class {
            ctrl = stack.iter().find(|d| d.name == "Controller").map(|c| {
                let object = c.args.trim_start().starts_with('{');
                let path_arg = if object { field(c.args, "path").unwrap_or("") } else { c.args };
                Ctrl {
                    class: name.to_string(),
                    paths: paths_arg(path_arg, consts),
                    version: if object { field(c.args, "version").map(literals) } else { None },
                    public: is_public(&stack),
                    guards: guards_of(&stack),
                }
            });
            continue;
        }
        let Some(ctrl) = &ctrl else { continue };
        let version = stack.iter().find(|d| d.name == "Version").map(|d| literals(d.args));
        let args = apiparams::handler_args(code, name_end);
        for d in stack.iter().filter(|d| ROUTE_DECORATORS.contains(&d.name)) {
            let method = d.name.to_ascii_uppercase();
            let versions: Vec<Option<String>> = {
                let list = version.as_ref().or(ctrl.version.as_ref()).unwrap_or(&cfg.default_version);
                if cfg.uri_versioning && !list.is_empty() {
                    list.iter().map(|v| Some(format!("{}{v}", cfg.version_prefix))).collect()
                } else {
                    vec![None]
                }
            };
            for base in &ctrl.paths {
                for own in paths_arg(d.args, consts).iter().flat_map(|p| expand_optional(p)) {
                    let bare_path = clean_path(&format!("{base}/{own}"));
                    let bare = route_segs(&bare_path);
                    let excluded = cfg.exclude.contains(&bare_path);
                    for v in &versions {
                        let prefix = if excluded { "" } else { cfg.prefix.as_str() };
                        let path =
                            format!("/{}", clean_path(&format!("{prefix}/{}/{bare_path}", v.as_deref().unwrap_or(""))));
                        out.push(Route {
                            method: method.clone(),
                            full: route_segs(&path),
                            bare: bare.clone(),
                            path,
                            handler: format!("{}.{name}", ctrl.class),
                            file: file.to_string(),
                            line: line_of(code, d.pos),
                            external: external_reason(
                                &bare,
                                &ctrl.class,
                                ctrl.public || is_public(&stack),
                                &format!("{},{}", ctrl.guards, guards_of(&stack)),
                            ),
                            params: dtos.params(index, &bare_path, &args),
                        });
                    }
                }
            }
        }
    }
    out
}

// ---- JS/TS clients --------------------------------------------------------------------------

fn base_of(value: &str, consts: &HashMap<String, String>) -> Base {
    // `env.URL || '/v1/'`: the fallback literal shows the shape of the real value.
    let raw = url_expr(value, consts).or_else(|| literals(value).pop());
    let Some(raw) = raw else { return Base::default() };
    let url = parse_url(&raw);
    if raw.chars().all(|c| c == WILD) {
        return Base::default();
    }
    Base { prefix: Some(url.segs), foreign: is_foreign(url.host.as_deref()) }
}

/// HTTP clients a file declares: `x = axios.create(…)` and `x: AxiosInstance`.
fn file_instances(code: &str, consts: &HashMap<String, String>) -> HashMap<String, Base> {
    let b = code.as_bytes();
    let mut out = HashMap::new();
    for (i, kw) in code.match_indices("axios.create(") {
        let head = code[..i].trim_end();
        let Some(head) = head.strip_suffix('=') else { continue };
        let name = ident_before(head.trim_end(), head.trim_end().len());
        let open = i + kw.len() - 1;
        let args = &code[open + 1..close(b, open).min(b.len())];
        let base = field(args, "baseURL").map(|v| base_of(v, consts)).unwrap_or_default();
        if !name.is_empty() {
            out.insert(name.to_string(), base);
        }
    }
    for (i, _) in code.match_indices("AxiosInstance") {
        let head = code[..i].trim_end();
        let Some(head) = head.strip_suffix(':') else { continue };
        let head = head.trim_end();
        let head = head.strip_suffix('?').unwrap_or(head);
        let name = ident_before(head, head.len());
        if !name.is_empty() {
            out.entry(name.to_string()).or_insert_with(Base::default);
        }
    }
    out
}

/// Not declared as an axios instance, but called like one.
fn looks_like_client(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with("api") || n.ends_with("http") || n.ends_with("client") || n.ends_with("httpservice") || n == "axios"
}

fn parse_calls<'a>(
    file: &str,
    code: &'a str,
    known: &dyn Fn(&str) -> Option<&'a Base>,
    consts: &HashMap<String, String>,
) -> Vec<Call> {
    let b = code.as_bytes();
    let no_base = Base::default();
    let mut out = Vec::new();
    let mut push = |base: &Base, method: String, raw: Option<String>, pos: usize| {
        let url = raw.as_deref().map(parse_url);
        let readable = url.as_ref().filter(|u| u.segs.iter().any(|s| matches!(s, Seg::Lit(_))) || u.host.is_some());
        let is_static = readable.is_some_and(|u| {
            matches!(u.segs.last(), Some(Seg::Lit(l)) if l.rsplit_once('.').is_some_and(|(_, e)| STATIC_EXT.contains(&e)))
        });
        // A URL with its own host ignores the client's base, one starting with an expression replaces it.
        let base = match readable {
            Some(u) if u.host.is_some() => Base { prefix: Some(vec![]), foreign: is_foreign(u.host.as_deref()) },
            Some(u) if u.leading_base => Base::default(),
            _ => base.clone(),
        };
        out.push(Call {
            method,
            segs: readable.map(|u| u.segs.clone()),
            base,
            file: file.to_string(),
            line: line_of(code, pos),
            is_static,
        });
    };

    for (dot, _) in code.match_indices('.') {
        let name = ident_at(code, dot + 1);
        if !HTTP_METHODS.contains(&name) {
            continue;
        }
        // `.get<Dto>(`
        let mut open = dot + 1 + name.len();
        if b.get(open) == Some(&b'<') {
            let mut depth = 0;
            while open < b.len() && b[open] != b';' {
                match b[open] {
                    b'<' => depth += 1,
                    b'>' if b[open - 1] != b'=' => depth -= 1,
                    _ => {}
                }
                open += 1;
                if depth == 0 {
                    break;
                }
            }
        }
        if b.get(open) != Some(&b'(') {
            continue;
        }
        let head = code[..dot].trim_end();
        let head = head.strip_suffix('?').unwrap_or(head);
        let receiver = ident_before(head, head.len());
        if receiver.is_empty() {
            continue;
        }
        let instance = known(receiver).or((receiver == "axios").then_some(&no_base));
        if instance.is_none() && !looks_like_client(receiver) {
            continue;
        }
        let args = &code[open + 1..close(b, open).min(b.len())];
        let (raw, method) = if args.trim_start().starts_with('{') {
            (field(args, "url").and_then(|u| url_expr(u, consts)), field(args, "method"))
        } else {
            (url_expr(args, consts), None)
        };
        let method = match name {
            "request" => method.and_then(|m| literals(m).pop()).unwrap_or_else(|| "get".into()),
            n => n.to_string(),
        };
        let method = method.to_ascii_uppercase();
        // `http.request(config)` replays a request made elsewhere, typically from an interceptor.
        if name == "request" && raw.as_deref().is_none_or(|r| r.chars().all(|c| c == WILD)) {
            continue;
        }
        match instance {
            Some(base) => push(base, method, raw, dot),
            // A map or a cache with a `.get` has plain keys; only a path says "this is a URL".
            None if raw.as_deref().is_some_and(|r| r.contains('/')) => push(&no_base, method, raw, dot),
            None => {}
        }
    }

    for (kw, instance) in [("fetch", &no_base), ("axios", &no_base)] {
        for i in keyword_at(code, kw) {
            let open = skip_ws(b, i + kw.len());
            if b.get(open) != Some(&b'(') {
                continue;
            }
            let args = &code[open + 1..close(b, open).min(b.len())];
            let object = args.trim_start().starts_with('{');
            let raw = if object { field(args, "url") } else { Some(args) }.and_then(|u| url_expr(u, consts));
            let readable = raw.as_deref().is_some_and(|r| r.chars().any(|c| c != WILD));
            // `fetch` is a popular name for a local function: only a readable URL counts.
            if !readable {
                continue;
            }
            let method = field(args, "method").and_then(|m| literals(m).pop()).unwrap_or_else(|| "get".into());
            push(instance, method.to_ascii_uppercase(), raw, i);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(p, c)| (p.to_string(), strip_comments(c))).collect()
    }

    fn routes(code: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> =
            scan_files(&files(&[("a.controller.ts", code)])).routes.into_iter().map(|r| (r.method, r.path)).collect();
        out.sort();
        out
    }

    fn pair(m: &str, p: &str) -> (String, String) {
        (m.to_string(), p.to_string())
    }

    #[test]
    fn nest_controllers_arrays_and_empty_paths() {
        let got = routes(
            r#"
@ApiTags("x")
@Controller("users")
export class UserController {
  @Get()
  list() {}

  @Get(":id")
  one(@Param("id") id: string, @Body() body: Dto) {}

  @Post(["a", "b"])
  @HttpCode(200)
  twice() {}

  // @Delete("commented")
  @Patch(':id/name?')
  rename() {}

  @Put('x/:id?')
  optional() {}
}

@Controller(["one", "two"])
class Other {
  @Delete()
  drop() {}
}

@Controller()
class Root {
  @Get("ping")
  ping() {}
}
"#,
        );
        assert_eq!(
            got,
            vec![
                pair("DELETE", "/one"),
                pair("DELETE", "/two"),
                pair("GET", "/ping"),
                pair("GET", "/users"),
                pair("GET", "/users/:id"),
                pair("PATCH", "/users/:id/name?"),
                pair("POST", "/users/a"),
                pair("POST", "/users/b"),
                pair("PUT", "/users/x"),
                pair("PUT", "/users/x/:id"),
            ]
        );
    }

    #[test]
    fn nest_global_prefix_and_uri_versioning() {
        let scanned = scan_files(&files(&[
            (
                "src/main.ts",
                r#"app.setGlobalPrefix("/api", { exclude: ["health", { path: "ping", method: RequestMethod.GET }] });
app.enableVersioning({ type: VersioningType.URI, defaultVersion: "1" });"#,
            ),
            (
                "src/a.controller.ts",
                r#"@Controller({ path: "cats", version: "2" })
class Cats {
  @Get()
  list() {}
  @Version("3")
  @Get("new")
  fresh() {}
}
@Controller("dogs")
class Dogs {
  @Get()
  list() {}
}
@Controller()
class Sys {
  @Get("health")
  health() {}
}"#,
            ),
        ]));
        let mut got: Vec<&str> = scanned.routes.iter().map(|r| r.path.as_str()).collect();
        got.sort();
        assert_eq!(got, vec!["/api/v1/dogs", "/api/v2/cats", "/api/v3/cats/new", "/v1/health"]);
    }

    #[test]
    fn marks_routes_for_outside_callers() {
        let scanned = scan_files(&files(&[(
            "a.controller.ts",
            r#"@Controller("fuze")
class FuzeWebhookController {
  @Post("events") @UseGuards(FuzeSigGuard) events() {}
}
@Controller("admin/webhooks")
class AdminWebhooks {
  @Get() list() {}
}
@Controller("public/pay")
class Pay {
  @Get(":id") page() {}
}
@Controller("auth")
class Auth {
  @Post("login") @Public() login() {}
  @Post("logout") logout() {}
  @Post("seed") @UseGuards(NonProductionGuard) seed() {}
  @Post("backfill-wallets") fill() {}
}
@Controller("health")
class Health {
  @Get() ok() {}
}"#,
        )]));
        let of = |p: &str| scanned.routes.iter().find(|r| r.path == p).unwrap().external.as_deref();
        assert_eq!(of("/fuze/events"), Some("webhook"));
        assert_eq!(of("/admin/webhooks"), None);
        assert_eq!(of("/public/pay/:id"), Some("public"));
        assert_eq!(of("/auth/login"), Some("public"));
        assert_eq!(of("/auth/logout"), None);
        assert_eq!(of("/auth/seed"), Some("dev"));
        assert_eq!(of("/auth/backfill-wallets"), Some("ops"));
        assert_eq!(of("/health"), Some("infra"));
    }

    #[test]
    fn routes_carry_the_parameters_of_their_handlers() {
        let scanned = scan_files(&files(&[
            (
                "src/a.controller.ts",
                r#"import { RenameDto } from "./a.dto";
@Controller("users")
class Users {
  @Patch(":id/name")
  async rename<T>(@Param("id") id: string, @Query("dry") dry?: boolean, @Body() body: RenameDto) {}
  @Get()
  list() {}
}"#,
            ),
            ("src/a.dto.ts", "export class RenameDto extends createZodDto(z.object({ name: z.string() })) {}"),
        ]));
        let of = |m: &str| &scanned.routes.iter().find(|r| r.method == m).unwrap().params;
        let names = |f: &[apiparams::Field]| f.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        let p = of("PATCH");
        assert_eq!(
            (names(&p.path), names(&p.query.fields), names(&p.body.fields)),
            (vec!["id".into()], vec!["dry".into()], vec!["name".into()])
        );
        assert_eq!(p.body.dto.as_deref(), Some("RenameDto"));
        assert_eq!(of("GET"), &Params::default());
    }

    fn calls(list: &[(&str, &str)]) -> Vec<(String, String)> {
        scan_files(&files(list))
            .calls
            .into_iter()
            .map(|c| (c.method, c.segs.as_ref().map_or("?".to_string(), |s| show_call(&c.base, s))))
            .collect()
    }

    #[test]
    fn client_calls_from_instances_and_fetch() {
        let got = calls(&[(
            "src/services/index.ts",
            r#"import axios, { type AxiosInstance } from 'axios'
export const baseInstance = axios.create({ baseURL: import.meta.env.VITE_BASE_URL })
const publicApi = axios.create({ baseURL: import.meta.env.VITE_BASE_URL || '/v1/' })
const A = 'accounts'
export const a = (id: string, q: string) => {
  baseInstance.get('accounts')
  baseInstance.get<Dto[]>(`accounts/${id}/deposit-address`, { params })
  baseInstance.post(
    `orders?limit=${q}`,
    body,
  )
  baseInstance.patch(`orders${q}`)
  baseInstance.delete(`${A}/${id}`)
  publicApi.get(`public/pay/${id}`)
  fetch('/v1/plain')
  fetch(`/v1/orders/${id}`, { method: 'POST' })
  axios.post(`${baseURL.replace(/\/+$/, '')}/telegram/session`, {})
  axios.post(`${baseUrl}contact-messages`, body)
  axios({ url: '/v1/x', method: 'put' })
  baseInstance.request({ url: 'y', method: 'patch' })
  baseInstance.request(config)
}
export const tg = (http: AxiosInstance, url: string) => ({
  list: () => http.get('/brand'),
  dyn: () => http.get(url),
})
const m = new Map()
m.get('a/b')
params.get('foo')
searchParams.get('/not/a/url')
store.get(someAtom)
web.get(id)
fetch()
fetch(req)
"#,
        )]);
        let want = [
            ("GET", "/accounts"),
            ("GET", "/accounts/:param/deposit-address"),
            ("POST", "/orders"),
            ("PATCH", "/orders"),
            ("DELETE", "/accounts/:param"),
            ("GET", "/v1/public/pay/:param"),
            ("POST", "/telegram/session"),
            ("POST", "/contact-messages"),
            ("PATCH", "/y"),
            ("GET", "/brand"),
            ("GET", "?"),
            ("GET", "/v1/plain"),
            ("POST", "/v1/orders/:param"),
            ("PUT", "/v1/x"),
        ];
        assert_eq!(got, want.iter().map(|(m, p)| pair(m, p)).collect::<Vec<_>>());
    }

    #[test]
    fn base_url_shapes() {
        let empty = HashMap::new();
        let segs = |s: &[&str]| s.iter().map(|x| Seg::Lit(x.to_string())).collect::<Vec<_>>();
        assert_eq!(base_of(" import.meta.env.X ", &empty), Base::default());
        assert_eq!(base_of("env.X || '/v1/'", &empty), Base { prefix: Some(segs(&["v1"])), foreign: false });
        assert_eq!(
            base_of("'http://localhost:3000/api'", &empty),
            Base { prefix: Some(segs(&["api"])), foreign: false }
        );
        assert_eq!(base_of("'https://api.stripe.com/v1'", &empty), Base { prefix: Some(segs(&["v1"])), foreign: true });
        assert_eq!(base_of("`${HOST}/api`", &empty), Base { prefix: Some(segs(&["api"])), foreign: false });
    }

    fn scanned(backend: &str, client: &str) -> (Scanned, Scanned) {
        (
            scan_files(&files(&[("src/a.controller.ts", backend), ("src/main.ts", "app.setGlobalPrefix('/v1');")])),
            scan_files(&files(&[("src/svc.ts", client)])),
        )
    }

    const BACK: &str = r#"
@Controller("accounts")
class Accounts {
  @Get() list() {}
  @Get("summary") summary() {}
  @Get(":id") one() {}
  @Post(":id/close") close() {}
  @Delete("orphan") orphan() {}
}
@Controller("files")
class Files {
  @Get("*") any() {}
}"#;

    #[test]
    fn matches_method_and_segments() {
        let (back, front) = scanned(
            BACK,
            r#"const api = axios.create({ baseURL: env.URL })
const pub = axios.create({ baseURL: env.URL || '/v1/' })
const ext = axios.create({ baseURL: 'https://api.other.com/v2' })
api.get('accounts')
api.get('accounts/summary')
api.get(`accounts/${id}`)
pub.post(`accounts/${id}/close`)
api.get(`files/${a}/${b}`)
api.post('accounts/summary/nope')
api.put(`accounts/${id}`)
api.get(someUrl)
ext.get('accounts')
fetch('/logo.svg')
fetch('https://cdn.example.com/x.json')
"#,
        );
        let l = link(&[("back", &back), ("front", &front)]);
        let got: Vec<(&str, &str)> =
            l.links.iter().map(|(_, _, r, _)| (r.1.method.as_str(), r.1.path.as_str())).collect();
        assert_eq!(
            got,
            vec![
                ("GET", "/v1/accounts"),
                ("GET", "/v1/accounts/summary"),
                ("GET", "/v1/accounts/:id"),
                ("POST", "/v1/accounts/:id/close"),
                ("GET", "/v1/files/*"),
            ]
        );
        let unmatched: Vec<(&str, &str, &[String])> =
            l.unmatched.iter().map(|(_, _, p, r, a)| (p.as_str(), *r, a.as_slice())).collect();
        assert_eq!(
            unmatched,
            vec![
                ("/accounts/summary/nope", "path", &[][..]),
                ("/accounts/:param", "method", &["GET".to_string()][..]),
                ("?", "dynamic", &[][..]),
            ]
        );
        assert_eq!(l.external, 3, "foreign instance, static file, CDN");
        let unused: Vec<&str> = l.unused.iter().map(|(_, r)| r.path.as_str()).collect();
        assert_eq!(unused, vec!["/v1/accounts/orphan"]);
    }

    #[test]
    fn a_wildcard_reaches_literal_routes_only_when_no_param_route_fits() {
        let (back, front) = scanned(
            r#"@Controller("reports")
class R {
  @Get("aging") a() {}
  @Get("cash") b() {}
}"#,
            "const api = axios.create({})\napi.get(`reports/${kind}`)",
        );
        let l = link(&[("back", &back), ("front", &front)]);
        assert_eq!(l.links.len(), 2);
        assert!(l.unused.is_empty());
    }

    #[test]
    fn a_ternary_inside_a_template_is_one_wildcard_reaching_both_routes() {
        let (back, front) = scanned(
            r#"@Controller("auth")
class A {
  @Post("confirm/enable") on() {}
  @Post("confirm/disable") off() {}
  @Post("confirm/other/deep") deep() {}
}"#,
            "const api = axios.create({})\napi.post(`auth/confirm/${on ? 'enable' : 'disable'}`, {})",
        );
        let l = link(&[("back", &back), ("front", &front)]);
        let mut got: Vec<&str> = l.links.iter().map(|(_, _, r, _)| r.1.path.as_str()).collect();
        got.sort();
        assert_eq!(got, vec!["/v1/auth/confirm/disable", "/v1/auth/confirm/enable"]);
        assert_eq!(l.matched, 1, "one call, however many routes it may reach");
        assert_eq!(l.unused.len(), 1);
    }

    #[test]
    fn a_backend_does_not_call_itself_and_its_misses_are_third_parties() {
        let (back, _) = scanned(BACK, "");
        let mut back = back;
        back.calls = scan_files(&files(&[(
            "s.ts",
            "const fx = axios.create({})\nfx.get('accounts')\nfx.get('rates')\nfx.get(url)",
        )]))
        .calls;
        let l = link(&[("back", &back)]);
        assert!(l.links.is_empty());
        assert!(l.unmatched.is_empty());
        assert_eq!(l.external, 3);
    }
}
