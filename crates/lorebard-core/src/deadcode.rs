//! Unused code in the linked JS/TS repos, found from the file-level import graph.
//!
//! * **Dead files** can't be reached by imports from any entry point: `main`/`index`, files named in
//!   `package.json` (main, bin, exports, scripts), framework routes (Next.js `app/` and `pages/`),
//!   config files in the repo root, migration/seed/script folders, and files loaded through globs
//!   such as `'**/*.entity{.ts,.js}'`.
//! * **Unused exports** live in reachable files, are imported by nobody and are not used inside
//!   their own file either.
//!
//! Tests are left out on both sides: they are never reported, and code used only by tests counts as
//! unused. The analysis is static and heuristic — names resolved at runtime (DI by string, reflection)
//! are invisible to it, so findings are leads to check, not orders to delete.

use crate::apilinks::UnusedEndpoint;
use crate::model::Module;
use crate::Workspace;
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;

pub(crate) const SOURCE_EXT: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];
pub(crate) const SKIP_DIRS: &[&str] =
    &["node_modules", "dist", "build", "out", ".next", "coverage", "vendor", ".turbo", ".output", "storybook-static"];
const ENTRY_DIRS: &[&str] = &[
    "migrations",
    "migration",
    "seeds",
    "seed",
    "seeders",
    "scripts",
    "script",
    "bin",
    "tools",
    "cypress",
    "playwright",
];
const NEXT_ROUTE_FILES: &[&str] = &[
    "page",
    "layout",
    "route",
    "loading",
    "error",
    "global-error",
    "not-found",
    "template",
    "default",
    "head",
    "opengraph-image",
    "twitter-image",
    "icon",
    "apple-icon",
    "sitemap",
    "robots",
    "manifest",
];
const DEFAULT_ENTRIES: &[&str] = &[
    "src/main",
    "src/index",
    "src/server",
    "src/app",
    "main",
    "index",
    "server",
    "app",
    "middleware",
    "src/middleware",
    "instrumentation",
    "src/instrumentation",
];
pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct DeadFile {
    pub repo: String,
    pub path: String,
    pub abs: String,
    pub module: Option<String>,
    pub lines: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeadExport {
    pub repo: String,
    pub path: String,
    pub abs: String,
    pub module: Option<String>,
    pub name: String,
    pub kind: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoScan {
    pub name: String,
    pub files: usize,
    pub entries: usize,
    /// Why the repo was not analysed (no local checkout, no JS/TS, no entry points).
    pub skipped: Option<String>,
}

/// A package in `package.json` that nothing uses.
#[derive(Debug, Clone, Serialize)]
pub struct DeadDep {
    pub repo: String,
    /// Repo-relative path of the `package.json`.
    pub path: String,
    pub abs: String,
    pub module: Option<String>,
    pub name: String,
    pub version: String,
    pub dev: bool,
    /// Imported, but only from unreachable files.
    pub only_dead: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct DeadReport {
    pub repos: Vec<RepoScan>,
    pub files: Vec<DeadFile>,
    pub exports: Vec<DeadExport>,
    pub deps: Vec<DeadDep>,
    /// Limits of the analysis worth saying out loud, such as dynamic loading in Python.
    pub notes: Vec<String>,
    /// HTTP routes no linked client calls; see [`crate::apilinks`].
    pub endpoints: Vec<UnusedEndpoint>,
}

pub fn analyze(ws: &Workspace) -> Result<DeadReport> {
    let modules = ws.modules()?;
    let mut report = DeadReport::default();
    for repo in &ws.manifest.repos {
        let skip = |why: &str| RepoScan { name: repo.name.clone(), files: 0, entries: 0, skipped: Some(why.into()) };
        let Some(root) = ws.repo_path(&repo.name).and_then(|p| dunce::canonicalize(p).ok()) else {
            report.repos.push(skip("нет локального пути"));
            continue;
        };
        let owners = Owners::new(&modules, &repo.name, &root);
        let owner = |path: &str| owners.owner(path);
        let mut scan = analyze_repo(&root);
        let python = crate::deadpy::analyze_repo(&root);
        let abs = |p: &str| root.join(p).to_string_lossy().replace('\\', "/");
        if scan.entries > 0 {
            let dead: HashSet<&str> = scan.dead_files.iter().map(|(p, _)| p.as_str()).collect();
            for d in crate::deadnpm::unused(&root, &dead) {
                report.deps.push(DeadDep {
                    repo: repo.name.clone(),
                    abs: abs(&d.manifest),
                    module: owner(&d.manifest),
                    path: d.manifest,
                    name: d.name,
                    version: d.version,
                    dev: d.dev,
                    only_dead: d.only_dead,
                });
            }
        }
        if python.result.files > 0 {
            // JS without entry points can't be judged, but must not sink the Python next to it.
            if scan.entries == 0 {
                scan = RepoResult::default();
            }
            scan.files += python.result.files;
            scan.entries += python.result.entries;
            scan.dead_files.extend(python.result.dead_files);
            scan.dead_exports.extend(python.result.dead_exports);
            report.notes.push(python_note(&repo.name, &python.dynamic));
        }
        if scan.files == 0 {
            report.repos.push(skip("нет JS/TS- и Python-файлов"));
            continue;
        }
        if scan.entries == 0 {
            report.repos.push(skip("не нашёл точек входа"));
            continue;
        }
        report.repos.push(RepoScan {
            name: repo.name.clone(),
            files: scan.files,
            entries: scan.entries,
            skipped: None,
        });
        for (path, lines) in scan.dead_files {
            report.files.push(DeadFile { repo: repo.name.clone(), abs: abs(&path), module: owner(&path), path, lines });
        }
        for (path, name, kind, line) in scan.dead_exports {
            report.exports.push(DeadExport {
                repo: repo.name.clone(),
                abs: abs(&path),
                module: owner(&path),
                path,
                name,
                kind,
                line,
            });
        }
    }
    report.endpoints = crate::apilinks::analyze(ws)?.unused;
    Ok(report)
}

fn python_note(repo: &str, dynamic: &[String]) -> String {
    const SHOWN: usize = 5;
    let base = "динамическая загрузка не прослеживается";
    if dynamic.is_empty() {
        return format!(
            "{repo}: Python — {base}; мест с вычисляемым импортом не нашёл, но getattr и вызовы снаружи тоже не видны"
        );
    }
    let more = dynamic.len().saturating_sub(SHOWN);
    let tail = if more > 0 { format!(" и ещё {more}") } else { String::new() };
    let shown = dynamic[..dynamic.len().min(SHOWN)].join(", ");
    format!(
        "{repo}: Python — {base}; импорт по вычисляемому имени: {shown}{tail}. То, что грузится там, может быть живым"
    )
}

/// Which module of a repo owns a repo-relative path: the longest matching `paths` prefix wins.
pub(crate) struct Owners(Vec<(String, String)>);

impl Owners {
    pub(crate) fn new(modules: &[Module], repo: &str, root: &Path) -> Self {
        Self(
            modules
                .iter()
                .filter(|m| m.meta.repo.as_deref() == Some(repo) || m.meta.id.starts_with(&format!("{repo}/")))
                .flat_map(|m| m.meta.paths.iter().map(|p| (checkout_relative(root, p), m.meta.id.clone())))
                .filter(|(p, _)| !p.is_empty())
                .collect(),
        )
    }

    pub(crate) fn owner(&self, path: &str) -> Option<String> {
        self.0
            .iter()
            .filter(|(p, _)| path == p || path.starts_with(&format!("{p}/")))
            .max_by_key(|(p, _)| p.len())
            .map(|(_, id)| id.clone())
    }
}

/// A module `paths` entry as a path relative to the checkout `root`. Monorepos often write them from
/// a parent dir (`back/src/x` for the checkout `…/back`); that prefix is dropped unless the path
/// exists as written.
fn checkout_relative(root: &Path, path: &str) -> String {
    let p = normalize(path.trim());
    if root.join(&p).exists() {
        return p;
    }
    let mut prefix = String::new();
    for dir in root.ancestors().take(2).filter_map(|a| a.file_name()) {
        prefix = format!("{}/{prefix}", dir.to_string_lossy());
        if let Some(rest) = p.strip_prefix(&prefix).filter(|r| root.join(r).exists()) {
            return rest.to_string();
        }
    }
    p
}

#[derive(Debug, Default)]
pub struct RepoResult {
    pub files: usize,
    pub entries: usize,
    /// (path, line count)
    pub dead_files: Vec<(String, usize)>,
    /// (path, name, kind, line)
    pub dead_exports: Vec<(String, String, String, usize)>,
}

/// Which names an import takes from its target; `None` means the whole module (namespace,
/// `export *`, `require`, dynamic `import()`).
type Names = Option<HashSet<String>>;

struct Parsed {
    code: String,
    imports: Vec<(String, Names)>,
    exports: Vec<(String, String, usize)>,
    /// CommonJS `module.exports` / `exports.x`: exports we can't enumerate, treat as all used.
    commonjs: bool,
}

pub fn analyze_repo(root: &Path) -> RepoResult {
    let files = source_files(root);
    let set: HashSet<&str> = files.iter().map(String::as_str).collect();
    let resolver = Resolver::new(root, &set);
    let mut parsed: HashMap<&str, Parsed> = HashMap::new();
    for f in &files {
        if let Ok(text) = std::fs::read_to_string(root.join(f)) {
            parsed.insert(f, parse(&text));
        }
    }

    // Entry points.
    let mut entries: HashSet<&str> = HashSet::new();
    let pkg = read_json(&root.join("package.json"));
    let next = pkg.as_ref().is_some_and(|p| {
        ["dependencies", "devDependencies"].iter().any(|k| p.get(k).and_then(|d| d.get("next")).is_some())
    });
    let globbed = glob_suffixes(parsed.values().map(|p| p.code.as_str()));
    for f in &files {
        let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
        let stem = name.split('.').next().unwrap_or(name);
        let segs: Vec<&str> = dir.split('/').collect();
        let routed = next && (segs.contains(&"pages") || (segs.contains(&"app") && NEXT_ROUTE_FILES.contains(&stem)));
        let by_glob = globbed.iter().any(|s| name.contains(&format!(".{s}.")));
        if dir.is_empty() || routed || by_glob || segs.iter().any(|s| ENTRY_DIRS.contains(s)) {
            entries.insert(f);
        }
    }
    let mut named: Vec<String> = DEFAULT_ENTRIES.iter().map(|s| s.to_string()).collect();
    if let Some(p) = &pkg {
        collect_pkg_paths(p, &mut named);
    }
    for n in named {
        if let Some(f) = resolver.file(&normalize(&n)) {
            entries.insert(f);
        }
    }

    // Import graph.
    let mut edges: HashMap<&str, Vec<(&str, &Names)>> = HashMap::new();
    for (f, p) in &parsed {
        let dir = f.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        for (spec, names) in &p.imports {
            if let Some(t) = resolver.resolve(dir, spec) {
                edges.entry(*f).or_default().push((t, names));
            }
        }
    }

    let mut reachable: HashSet<&str> = entries.clone();
    let mut queue: VecDeque<&str> = entries.iter().copied().collect();
    while let Some(f) = queue.pop_front() {
        for (t, _) in edges.get(f).into_iter().flatten() {
            if reachable.insert(t) {
                queue.push_back(t);
            }
        }
    }

    let mut result = RepoResult { files: files.len(), entries: entries.len(), ..Default::default() };
    for f in &files {
        if !reachable.contains(f.as_str()) {
            let lines = parsed.get(f.as_str()).map(|p| p.code.lines().count()).unwrap_or(0);
            result.dead_files.push((f.clone(), lines));
        }
    }

    // Names each file is imported for.
    let mut used: HashMap<&str, Option<HashSet<&str>>> = HashMap::new();
    for targets in edges.values() {
        for (t, names) in targets {
            let slot = used.entry(t).or_insert_with(|| Some(HashSet::new()));
            match (names, slot.as_mut()) {
                (None, _) => *slot = None,
                (Some(n), Some(s)) => s.extend(n.iter().map(String::as_str)),
                (Some(_), None) => {}
            }
        }
    }
    let mut files_sorted: Vec<&str> = reachable.iter().copied().filter(|f| !entries.contains(f)).collect();
    files_sorted.sort();
    for f in files_sorted {
        let Some(p) = parsed.get(f) else { continue };
        let names = match used.get(f) {
            Some(None) => continue,
            Some(Some(n)) => Some(n),
            None => None,
        };
        if p.commonjs {
            continue;
        }
        for (name, kind, line) in &p.exports {
            if names.is_some_and(|n| n.contains(name.as_str())) {
                continue;
            }
            if name != "default" && word_count(&p.code, name) > 1 {
                continue;
            }
            result.dead_exports.push((f.to_string(), name.clone(), kind.clone(), *line));
        }
    }
    result
}

fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    // `.spec.`, `.e2e-spec.`, `.fakes-spec.`, `.fixture-spec.`, `.test.`, `.mock.`, `.stories.` …
    let stem_parts: Vec<&str> = name.split('.').skip(1).collect();
    stem_parts.iter().any(|p| {
        p.ends_with("spec")
            || p.ends_with("test")
            || matches!(*p, "mock" | "mocks" | "fixture" | "fixtures" | "stories")
    }) || name.ends_with(".d.ts")
        || path.split('/').any(|s| matches!(s, "test" | "tests" | "__tests__" | "__mocks__" | "e2e"))
}

/// Repo-relative `a/b.ts` paths of every non-test source file.
pub(crate) fn source_files(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !(name.starts_with('.') || SKIP_DIRS.contains(&name.as_ref()))
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES))
        .filter(|e| e.path().extension().is_some_and(|x| SOURCE_EXT.contains(&x.to_string_lossy().as_ref())))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(|p| p.to_string_lossy().replace('\\', "/")))
        .filter(|p| !is_test(p))
        .collect();
    out.sort();
    out
}

pub(crate) fn read_json(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let code = strip_comments(&text);
    // tsconfig allows trailing commas.
    let mut clean = String::with_capacity(code.len());
    let chars: Vec<char> = code.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if *c == ',' && chars[i + 1..].iter().find(|c| !c.is_whitespace()).is_some_and(|n| matches!(n, '}' | ']')) {
            continue;
        }
        clean.push(*c);
    }
    serde_json::from_str(&clean).ok()
}

/// File paths named by package.json `main`, `module`, `bin`, `exports` and `scripts`.
fn collect_pkg_paths(pkg: &serde_json::Value, out: &mut Vec<String>) {
    fn strings(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::String(s) => out.push(s.clone()),
            serde_json::Value::Object(m) => m.values().for_each(|v| strings(v, out)),
            serde_json::Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for k in ["main", "module", "bin", "exports", "source", "types"] {
        if let Some(v) = pkg.get(k) {
            strings(v, &mut found);
        }
    }
    if let Some(scripts) = pkg.get("scripts").and_then(|s| s.as_object()) {
        for cmd in scripts.values().filter_map(|v| v.as_str()) {
            found.extend(
                cmd.split_whitespace()
                    .map(|t| t.trim_matches(|c| c == '"' || c == '\''))
                    .filter(|t| SOURCE_EXT.iter().any(|e| t.ends_with(&format!(".{e}"))))
                    .map(String::from),
            );
        }
    }
    for f in found {
        // `dist/main.js` built from `src/main.ts`.
        let f = f.trim_start_matches("./").to_string();
        if let Some(rest) = f.strip_prefix("dist/").or_else(|| f.strip_prefix("build/")) {
            out.push(format!("src/{rest}"));
        }
        out.push(f);
    }
}

/// `'**/*.entity{.ts,.js}'` → `entity`: files loaded by an ORM or framework glob, not by imports.
fn glob_suffixes<'a>(codes: impl Iterator<Item = &'a str>) -> HashSet<String> {
    let mut out = HashSet::new();
    for code in codes {
        let mut rest = code;
        while let Some(i) = rest.find("*.") {
            rest = &rest[i + 2..];
            let word: String =
                rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            let after = rest[word.len()..].chars().next();
            if !word.is_empty()
                && !SOURCE_EXT.contains(&word.as_str())
                && word != "json"
                && matches!(after, Some('.' | '{'))
            {
                out.insert(word);
            }
        }
    }
    out
}

struct Resolver<'a> {
    files: &'a HashSet<&'a str>,
    base_url: Option<String>,
    /// (`@/` prefix, [`src/` targets]) from tsconfig `paths`; exact aliases have no trailing `*`.
    paths: Vec<(String, bool, Vec<String>)>,
}

impl<'a> Resolver<'a> {
    fn new(root: &Path, files: &'a HashSet<&'a str>) -> Self {
        let opts = ["tsconfig.json", "jsconfig.json", "tsconfig.base.json"]
            .iter()
            .find_map(|f| read_json(&root.join(f)))
            .and_then(|t| t.get("compilerOptions").cloned());
        let base_url = opts.as_ref().and_then(|o| o.get("baseUrl")).and_then(|b| b.as_str()).map(normalize);
        let base = base_url.clone().unwrap_or_default();
        let mut paths = Vec::new();
        if let Some(map) = opts.as_ref().and_then(|o| o.get("paths")).and_then(|p| p.as_object()) {
            for (key, targets) in map {
                let wild = key.ends_with('*');
                let targets = targets
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str())
                    .map(|t| normalize(&format!("{base}/{}", t.trim_end_matches('*'))))
                    .collect();
                paths.push((key.trim_end_matches('*').to_string(), wild, targets));
            }
        }
        Self { files, base_url, paths }
    }

    fn resolve(&self, from_dir: &str, spec: &str) -> Option<&'a str> {
        if spec.starts_with('.') {
            return self.file(&normalize(&format!("{from_dir}/{spec}")));
        }
        for (prefix, wild, targets) in &self.paths {
            let rest = if *wild { spec.strip_prefix(prefix.as_str()) } else { (spec == prefix).then_some("") };
            if let Some(rest) = rest {
                if let Some(f) = targets.iter().find_map(|t| self.file(&normalize(&format!("{t}/{rest}")))) {
                    return Some(f);
                }
            }
        }
        if let Some(base) = &self.base_url {
            if let Some(f) = self.file(&normalize(&format!("{base}/{spec}"))) {
                return Some(f);
            }
        }
        if spec.starts_with("src/") {
            return self.file(&normalize(spec));
        }
        None
    }

    /// `a/b` → the first of `a/b`, `a/b.ts`, …, `a/b/index.ts`, … that exists.
    fn file(&self, p: &str) -> Option<&'a str> {
        let p = p.trim_end_matches('/');
        let mut tries = vec![p.to_string()];
        for (js, ts) in [(".js", ".ts"), (".jsx", ".tsx"), (".mjs", ".mts"), (".cjs", ".cts")] {
            if let Some(stem) = p.strip_suffix(js) {
                tries.push(format!("{stem}{ts}"));
            }
        }
        for e in SOURCE_EXT {
            tries.push(format!("{p}.{e}"));
        }
        for e in SOURCE_EXT {
            tries.push(format!("{p}/index.{e}"));
        }
        tries.into_iter().find_map(|t| self.files.get(t.as_str()).copied())
    }
}

/// Resolves `.` and `..` in a `/`-separated relative path.
pub(crate) fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// Replaces comments with spaces (newlines kept, so line numbers survive); strings stay intact.
pub(crate) fn strip_comments(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            out.push_str("  ");
            i += 2;
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                out.push(if b[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            out.push_str("  ");
            i += 2;
        } else if matches!(c, '\'' | '"' | '`') {
            out.push(c);
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == '\\' && i + 1 < b.len() {
                    out.push(b[i]);
                    i += 1;
                }
                if c != '`' && b[i] == '\n' {
                    break;
                }
                out.push(b[i]);
                i += 1;
            }
            if i < b.len() {
                out.push(b[i]);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

pub(crate) fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Occurrences of `name` as a whole identifier.
pub(crate) fn word_count(code: &str, name: &str) -> usize {
    code.match_indices(name)
        .filter(|(i, _)| {
            let before = code[..*i].chars().next_back();
            let after = code[i + name.len()..].chars().next();
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
        .count()
}

/// Positions of `kw` as a keyword (not part of an identifier or a property access).
pub(crate) fn keyword_at(code: &str, kw: &str) -> Vec<usize> {
    code.match_indices(kw)
        .map(|(i, _)| i)
        .filter(|i| {
            let before = code[..*i].chars().next_back();
            let after = code[i + kw.len()..].chars().next();
            !before.is_some_and(|c| is_ident(c) || c == '.') && !after.is_some_and(is_ident)
        })
        .collect()
}

/// The string literal at the start of `s` (after whitespace), if any.
fn literal(s: &str) -> Option<String> {
    let s = s.trim_start();
    let q = s.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let end = s[1..].find(q)?;
    Some(s[1..1 + end].to_string())
}

/// Names in an import/export clause body: `a, b as c, type d` → (original, local) pairs.
fn clause_names(body: &str) -> Vec<(String, String)> {
    body.split(',')
        .filter_map(|part| {
            let words: Vec<&str> = part.split_whitespace().filter(|w| *w != "type").collect();
            match words.as_slice() {
                [n] => Some((n.to_string(), n.to_string())),
                [n, "as", a] => Some((n.to_string(), a.to_string())),
                _ => None,
            }
        })
        .collect()
}

pub(crate) fn line_of(code: &str, pos: usize) -> usize {
    code[..pos].matches('\n').count() + 1
}

fn parse(text: &str) -> Parsed {
    let code = strip_comments(text);
    let mut imports = Vec::new();
    let mut exports = Vec::new();

    for i in keyword_at(&code, "import") {
        let rest = code[i + 6..].trim_start();
        if let Some(call) = rest.strip_prefix('(') {
            if let Some(spec) = literal(call) {
                imports.push((spec, None));
            }
            continue;
        }
        if let Some(spec) = literal(rest) {
            imports.push((spec, Some(HashSet::new())));
            continue;
        }
        // `import <clause> from '<spec>'`
        let Some(from) = keyword_at(rest, "from").into_iter().next() else { continue };
        let clause = &rest[..from];
        if clause.contains(';') || clause.contains('=') {
            continue; // `import x = require()` or something that isn't an import statement
        }
        let Some(spec) = literal(&rest[from + 4..]) else { continue };
        let clause = clause.trim().strip_prefix("type ").unwrap_or(clause.trim());
        if clause.contains('*') {
            imports.push((spec, None));
            continue;
        }
        let mut names = HashSet::new();
        let (head, braces) = match clause.find('{') {
            Some(b) => (&clause[..b], Some(&clause[b + 1..clause.rfind('}').unwrap_or(clause.len())])),
            None => (clause, None),
        };
        if !head.trim().trim_end_matches(',').trim().is_empty() {
            names.insert("default".to_string());
        }
        if let Some(body) = braces {
            names.extend(clause_names(body).into_iter().map(|(orig, _)| orig));
        }
        imports.push((spec, Some(names)));
    }

    for i in keyword_at(&code, "require") {
        if let Some(spec) = code[i + 7..].trim_start().strip_prefix('(').and_then(literal) {
            imports.push((spec, None));
        }
    }

    for i in keyword_at(&code, "export") {
        let line = line_of(&code, i);
        let rest = code[i + 6..].trim_start();
        if rest.starts_with('*') {
            if let Some(f) = keyword_at(rest, "from").into_iter().next() {
                if let Some(spec) = literal(&rest[f + 4..]) {
                    imports.push((spec, None));
                }
            }
            continue;
        }
        let rest_t = rest.strip_prefix("type ").filter(|r| r.trim_start().starts_with('{')).unwrap_or(rest);
        if let Some(body_start) = rest_t.strip_prefix('{') {
            let Some(close) = body_start.find('}') else { continue };
            let pairs = clause_names(&body_start[..close]);
            let after = &body_start[close + 1..];
            let from = after.trim_start().strip_prefix("from").and_then(literal);
            match from {
                // Re-export: counts as using those names from the source; not reported itself.
                Some(spec) => imports.push((spec, Some(pairs.into_iter().map(|(o, _)| o).collect()))),
                None => exports.extend(pairs.into_iter().map(|(_, a)| (a, "other".to_string(), line))),
            }
            continue;
        }
        if rest.starts_with("default") {
            exports.push(("default".to_string(), "default".to_string(), line));
            continue;
        }
        if rest.starts_with('=') {
            continue;
        }
        let words: Vec<&str> = rest
            .split(|c: char| c.is_whitespace() || c == '(' || c == '<' || c == '{' || c == ':' || c == '=')
            .filter(|w| !w.is_empty())
            .take(5)
            .collect();
        let mut kind = "";
        let mut name = None;
        for w in words {
            match w {
                "declare" | "async" | "abstract" => {}
                "function" | "function*" | "class" | "interface" | "type" | "enum" | "namespace" | "module" => {
                    kind = w.trim_end_matches('*');
                }
                "const" | "let" | "var" => {
                    if kind.is_empty() {
                        kind = "const";
                    }
                }
                other => {
                    if !kind.is_empty() {
                        name = Some(other.trim_start_matches('*').to_string());
                    }
                    break;
                }
            }
        }
        if let Some(n) = name.filter(|n| n.chars().all(is_ident) && !n.is_empty() && n != "enum") {
            exports.push((n, kind.to_string(), line));
        }
    }

    let commonjs =
        code.contains("module.exports") || keyword_at(&code, "exports").iter().any(|i| code[i + 7..].starts_with('.'));
    Parsed { code, imports, exports, commonjs }
}

/// Per-module counts, for the graph: module id → (dead files, unused exports).
pub fn by_module(report: &DeadReport) -> BTreeMap<String, (usize, usize)> {
    let mut out: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for f in &report.files {
        if let Some(m) = &f.module {
            out.entry(m.clone()).or_default().0 += 1;
        }
    }
    for e in &report.exports {
        if let Some(m) = &e.module {
            out.entry(m.clone()).or_default().1 += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_imports_and_exports() {
        let p = parse(
            r#"import D, { a, b as c, type T } from './x';
import * as ns from "./ns";
import './side';
const lazy = await import('./lazy');
const r = require('./req');
export { a as A, q } from './re';
export * from './all';
export const one = 1, two = 2;
export async function run() {}
export default class Thing {}
export interface Shape {}
export type Alias = string;
export enum Color { Red }
export { local as renamed };
// import { nope } from './commented';
const s = "import { fake } from './string'";
"#,
        );
        let find = |spec: &str| p.imports.iter().find(|(s, _)| s == spec).map(|(_, n)| n.clone());
        let mut x: Vec<String> = find("./x").unwrap().unwrap().into_iter().collect();
        x.sort();
        assert_eq!(x, vec!["T", "a", "b", "default"]);
        assert_eq!(find("./ns"), Some(None));
        assert_eq!(find("./side"), Some(Some(HashSet::new())));
        assert_eq!(find("./lazy"), Some(None));
        assert_eq!(find("./req"), Some(None));
        assert_eq!(find("./all"), Some(None));
        let mut re: Vec<String> = find("./re").unwrap().unwrap().into_iter().collect();
        re.sort();
        assert_eq!(re, vec!["a", "q"]);
        assert!(find("./commented").is_none());
        let names: Vec<&str> = p.exports.iter().map(|(n, ..)| n.as_str()).collect();
        assert_eq!(names, vec!["one", "run", "default", "Shape", "Alias", "Color", "renamed"]);
    }

    #[test]
    fn monorepo_style_module_paths_own_findings() {
        let tmp = tempfile::tempdir().unwrap();
        let back = tmp.path().join("mono/back");
        let w = |p: &str, s: &str| {
            std::fs::create_dir_all(back.join(p).parent().unwrap()).unwrap();
            std::fs::write(back.join(p), s).unwrap();
        };
        w("src/main.ts", "console.log(1);");
        w("src/modules/billing/orphan.ts", "export const a = 1;");
        w("src/modules/auth/orphan.ts", "export const b = 1;");
        let mut ws = Workspace::init(&tmp.path().join("ctx"), "t", "").unwrap();
        ws.add_repo(
            crate::config::RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() },
            Some(&back),
        )
        .unwrap();
        let module = |id: &str, path: &str| {
            ws.upsert_module(crate::model::ModulePatch {
                id: id.into(),
                paths: Some(vec![path.into()]),
                ..Default::default()
            })
            .unwrap();
        };
        // Written relative to the monorepo root, and relative to the checkout with `./` and `/`.
        module("back/billing", "back/src/modules/billing");
        module("back/auth", "./src/modules/auth/");
        let report = analyze(&ws).unwrap();
        let owners: Vec<(&str, Option<&str>)> =
            report.files.iter().map(|f| (f.path.as_str(), f.module.as_deref())).collect();
        assert_eq!(
            owners,
            vec![
                ("src/modules/auth/orphan.ts", Some("back/auth")),
                ("src/modules/billing/orphan.ts", Some("back/billing")),
            ]
        );
    }

    #[test]
    fn finds_dead_files_and_exports() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let w = |p: &str, s: &str| {
            std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            std::fs::write(r.join(p), s).unwrap();
        };
        w("tsconfig.json", r#"{ "compilerOptions": { "baseUrl": "./", "paths": { "@/*": ["src/*"] }, } }"#);
        w("src/main.ts", "import { used } from './lib/util';\nimport { Svc } from '@/svc';\nused(); new Svc();");
        w(
            "src/lib/util.ts",
            "export function used() {}\nexport function unused() {}\nexport const local = 1;\nconsole.log(local);",
        );
        w("src/svc/index.ts", "export class Svc {}");
        w("src/orphan.ts", "import { used } from './lib/util';\nexport const x = used;");
        w("src/orphan.spec.ts", "import { x } from './orphan';");
        w("src/user.entity.ts", "export class User {}");
        w("src/db.ts", "export default { entities: ['dist/**/*.entity{.ts,.js}'] };");
        w("src/migrations/1-init.ts", "export class Init {}");
        let res = analyze_repo(r);
        let dead: Vec<&str> = res.dead_files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(dead, vec!["src/db.ts", "src/orphan.ts"]);
        let exports: Vec<(&str, &str)> = res.dead_exports.iter().map(|(p, n, ..)| (p.as_str(), n.as_str())).collect();
        assert_eq!(exports, vec![("src/lib/util.ts", "unused")]);
    }
}
