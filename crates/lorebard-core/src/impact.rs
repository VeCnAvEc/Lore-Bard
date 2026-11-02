//! Blast radius of a change: which modules a diff touches, who depends on them (across
//! repos, nearest first), what went wrong there before, and which docs and risks apply.

use crate::focus::{resolve_input, PathMap};
use crate::gitlog::{self, RepoLoc};
use crate::model::{Entry, Module};
use crate::util::clip;
use crate::{frontmatter, stale, Workspace};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const DEFAULT_LIMIT: usize = 15;
/// Entries per history section.
const MAX_ENTRIES: usize = 6;
/// Files listed per module in the text report (`--json` has them all).
const MAX_FILES_SHOWN: usize = 5;

#[derive(Default)]
pub struct Options {
    /// Only what is staged for commit.
    pub staged: bool,
    /// Compare the branch with this ref (`<ref>...HEAD`).
    pub base: Option<String>,
    /// Alone: treat these as touched. With `staged` / `base`: limit the diff to them.
    pub paths: Vec<PathBuf>,
    /// Max dependents listed; `None` = [`DEFAULT_LIMIT`].
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct TouchedModule {
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    pub summary: String,
    pub files: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Dependent {
    pub id: String,
    pub repo: Option<String>,
    pub summary: String,
    /// Hops from the nearest touched module; 1 = depends on it directly.
    pub distance: usize,
    /// The module one hop closer to the change.
    pub via: String,
}

#[derive(Debug, Serialize)]
pub struct HistoryItem {
    pub id: String,
    pub date: DateTime<Utc>,
    pub kind: String,
    pub title: String,
    pub modules: Vec<String>,
    /// The start of the entry's `## Reason`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub file: String,
}

#[derive(Debug, Serialize)]
pub struct StaleDoc {
    pub id: String,
    pub updated: DateTime<Utc>,
    pub commits: usize,
}

#[derive(Debug, Serialize)]
pub struct Impact {
    /// What was compared, e.g. `working tree`.
    pub source: String,
    /// The linked repo at cwd, if any.
    pub repo: Option<String>,
    pub modules: Vec<TouchedModule>,
    /// Changed files no module owns.
    pub unowned: Vec<String>,
    /// Nearest first, at most the limit.
    pub dependents: Vec<Dependent>,
    /// Before the limit.
    pub dependents_total: usize,
    pub dependents_direct: usize,
    pub recent: Vec<HistoryItem>,
    /// Older fixes and incidents on the touched modules, not repeated from `recent`.
    pub fixes: Vec<HistoryItem>,
    pub stale: Vec<StaleDoc>,
    pub risks: Vec<RiskHit>,
}

// ---- open risks ----------------------------------------------------------

/// A risk read from `risks/*.md` frontmatter. Deliberately a tiny tolerant reader, independent
/// of any richer risk model: files that do not parse are skipped, missing fields stay empty.
#[derive(Debug, Clone, Serialize)]
pub struct OpenRisk {
    pub id: String,
    pub title: String,
    pub severity: String,
    pub modules: Vec<String>,
    pub files: Vec<String>,
    pub file: String,
}

#[derive(Debug, Serialize)]
pub struct RiskHit {
    #[serde(flatten)]
    pub risk: OpenRisk,
    /// `touched` or `dependent`: where it sits relative to this change.
    pub relation: &'static str,
}

fn yaml_str(v: &serde_yaml::Value, key: &str) -> String {
    v.get(key).and_then(|s| s.as_str()).unwrap_or_default().trim().to_string()
}

fn yaml_list(v: &serde_yaml::Value, key: &str) -> Vec<String> {
    let items = v.get(key).and_then(|l| l.as_sequence());
    items.into_iter().flatten().filter_map(|s| s.as_str()).map(String::from).collect()
}

fn severity_rank(s: &str) -> usize {
    ["critical", "high", "medium", "low"].iter().position(|x| *x == s).unwrap_or(4)
}

fn read_risk(root: &Path, path: &Path) -> Option<OpenRisk> {
    let text = std::fs::read_to_string(path).ok()?;
    let (fm, _) = frontmatter::split(&text)?;
    let v: serde_yaml::Value = serde_yaml::from_str(fm).ok()?;
    let status = yaml_str(&v, "status").to_lowercase();
    if ["fixed", "wontfix", "closed", "resolved"].contains(&status.as_str()) {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let id = Some(yaml_str(&v, "id")).filter(|s| !s.is_empty()).unwrap_or(stem);
    let title = Some(yaml_str(&v, "title")).filter(|s| !s.is_empty()).unwrap_or_else(|| id.clone());
    Some(OpenRisk {
        id,
        title,
        severity: yaml_str(&v, "severity").to_lowercase(),
        modules: yaml_list(&v, "modules"),
        files: yaml_list(&v, "files"),
        file: crate::util::rel_slash(path, root),
    })
}

/// Open risks of the project, most severe first. Empty when there is no `risks/` dir.
pub fn open_risks(ws: &Workspace) -> Vec<OpenRisk> {
    let is_md = |p: &Path| p.extension().and_then(|x| x.to_str()) == Some("md");
    let mut out: Vec<OpenRisk> = WalkDir::new(ws.root.join("risks"))
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_md(e.path()))
        .filter_map(|e| read_risk(&ws.root, e.path()))
        .collect();
    out.sort_by(|a, b| severity_rank(&a.severity).cmp(&severity_rank(&b.severity)).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Whether a risk's `files` entry (`repo/src/x.ts:109`) is this absolute path.
fn risk_names_file(risk_file: &str, abs: &str) -> bool {
    let rf = risk_file.replace('\\', "/");
    let rf = match rf.rsplit_once(':') {
        Some((p, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => p.to_string(),
        _ => rf,
    };
    let rf = rf.trim_start_matches("./");
    let abs = abs.replace('\\', "/");
    !rf.is_empty() && (abs == rf || abs.ends_with(&format!("/{rf}")))
}

// ---- which files changed ---------------------------------------------------

/// Explicit paths; a directory stands for the tracked files inside it.
fn explicit(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = vec![];
    for p in paths {
        let abs = resolve_input(p);
        let tracked = abs.is_dir().then(|| {
            let loc = RepoLoc::new(&abs).ok()?;
            let list = gitlog::git(&abs, &["ls-files", "--full-name", "-z"]).ok()?;
            Some(list.split('\0').filter(|f| !f.is_empty()).map(|f| loc.top.join(f)).collect::<Vec<_>>())
        });
        match tracked.flatten() {
            Some(files) if !files.is_empty() => out.extend(files),
            _ => out.push(abs),
        }
    }
    out
}

fn git_loc(cwd: &Path) -> Result<RepoLoc> {
    RepoLoc::new(cwd).with_context(|| format!("{} is not inside a git repository", cwd.display()))
}

/// What is being compared, and the changed files.
fn changed(cwd: &Path, o: &Options) -> Result<(String, Vec<PathBuf>)> {
    if !o.staged && o.base.is_none() {
        if !o.paths.is_empty() {
            return Ok(("given paths".into(), explicit(&o.paths)));
        }
        let loc = git_loc(cwd)?;
        let out = gitlog::git(cwd, &["--no-optional-locks", "status", "--porcelain", "-z", "-uall", "--no-renames"])?;
        let files = out.split('\0').filter_map(|e| e.get(3..)).filter(|f| !f.is_empty());
        return Ok(("working tree".into(), files.map(|f| loc.top.join(f)).collect()));
    }
    if o.staged && o.base.is_some() {
        bail!("use either --staged or --base, not both");
    }
    let loc = git_loc(cwd)?;
    let mut args: Vec<String> = ["-c", "diff.relative=false", "diff", "--name-only", "-z", "--no-renames"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let source = match &o.base {
        Some(base) => {
            if base.starts_with('-') {
                bail!("invalid ref `{base}`");
            }
            args.push(format!("{base}...HEAD"));
            format!("{base}...HEAD")
        }
        None => {
            args.push("--cached".into());
            "staged changes".to_string()
        }
    };
    args.push("--".into());
    args.extend(o.paths.iter().map(|p| p.to_string_lossy().into_owned()));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = gitlog::git(cwd, &refs)?;
    Ok((source, out.split('\0').filter(|f| !f.is_empty()).map(|f| loc.top.join(f)).collect()))
}

// ---- analysis --------------------------------------------------------------

/// Text of a `## heading` section, on one line and shortened.
fn section(body: &str, heading: &str) -> Option<String> {
    let mut lines = body.lines().skip_while(|l| l.trim() != format!("## {heading}"));
    lines.next()?;
    let text: Vec<&str> =
        lines.take_while(|l| !l.starts_with("## ")).map(str::trim).filter(|l| !l.is_empty()).collect();
    (!text.is_empty()).then(|| clip(&text.join(" "), 160))
}

fn history_item(e: &Entry) -> HistoryItem {
    HistoryItem {
        id: e.meta.id.clone(),
        date: e.meta.date,
        kind: e.meta.kind.clone(),
        title: e.meta.title.clone(),
        modules: e.meta.modules.clone(),
        reason: section(&e.body, "Reason"),
        file: e.file.clone(),
    }
}

/// Everything that depends on `touched`, directly or not, in breadth-first order.
fn dependents_of(modules: &[Module], touched: &[String]) -> Vec<Dependent> {
    let mut users: HashMap<&str, Vec<&Module>> = HashMap::new();
    for m in modules {
        for d in &m.meta.depends_on {
            users.entry(d).or_default().push(m);
        }
    }
    let mut seen: HashSet<&str> = touched.iter().map(String::as_str).collect();
    let mut frontier: Vec<&str> = touched.iter().map(String::as_str).collect();
    let mut found = vec![];
    let mut distance = 1;
    while !frontier.is_empty() {
        let mut next = vec![];
        for cur in frontier {
            for u in users.get(cur).into_iter().flatten() {
                if seen.insert(&u.meta.id) {
                    next.push(u.meta.id.as_str());
                    found.push(Dependent {
                        id: u.meta.id.clone(),
                        repo: u.meta.repo.clone(),
                        summary: u.meta.summary.clone(),
                        distance,
                        via: cur.to_string(),
                    });
                }
            }
        }
        frontier = next;
        distance += 1;
    }
    found
}

pub fn analyze(ws: &Workspace, cwd: &Path, o: &Options) -> Result<Impact> {
    let (source, files) = changed(cwd, o)?;
    let modules = ws.modules()?;
    let map = PathMap::new(ws, &modules);
    let top = RepoLoc::new(cwd).ok().map(|l| l.top);
    let shown = |f: &Path| -> String {
        let rel = top.as_ref().and_then(|t| f.strip_prefix(t).ok()).unwrap_or(f);
        rel.to_string_lossy().replace('\\', "/")
    };

    let mut owned: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut unowned = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for f in &files {
        paths.insert(f.to_string_lossy().into_owned());
        match map.owner(f) {
            Some(o) => owned.entry(o.module.meta.id.clone()).or_default().push(shown(f)),
            None => {
                unowned.insert(shown(f));
            }
        }
    }
    let by_id: HashMap<&str, &Module> = modules.iter().map(|m| (m.meta.id.as_str(), m)).collect();
    let mut touched: Vec<TouchedModule> = owned
        .into_iter()
        .map(|(id, mut files)| {
            files.sort();
            files.dedup();
            let m = by_id[id.as_str()];
            let (title, repo, summary) = (m.meta.title.clone(), m.meta.repo.clone(), m.meta.summary.clone());
            TouchedModule { id, title, repo, summary, files }
        })
        .collect();
    touched.sort_by(|a, b| b.files.len().cmp(&a.files.len()).then_with(|| a.id.cmp(&b.id)));
    let mut ids: Vec<String> = touched.iter().map(|t| t.id.clone()).collect();
    ids.sort();

    // Nearest first; at equal distance other repos come first — that is what a reviewer misses.
    let touched_repos: HashSet<Option<&str>> = touched.iter().map(|t| t.repo.as_deref()).collect();
    let mut dependents = dependents_of(&modules, &ids);
    dependents.sort_by_key(|d| (d.distance, touched_repos.contains(&d.repo.as_deref()), d.id.clone()));
    let dependents_total = dependents.len();
    let dependents_direct = dependents.iter().filter(|d| d.distance == 1).count();
    dependents.truncate(o.limit.unwrap_or(DEFAULT_LIMIT));

    let inside = |m: &str, t: &str| m == t || m.strip_prefix(t).is_some_and(|r| r.starts_with('/'));
    let entries = ws.entries()?;
    let relevant: Vec<&Entry> =
        entries.iter().filter(|e| e.meta.modules.iter().any(|m| ids.iter().any(|t| inside(m, t)))).collect();
    let recent: Vec<HistoryItem> = relevant.iter().take(MAX_ENTRIES).map(|e| history_item(e)).collect();
    let fixes: Vec<HistoryItem> = relevant
        .iter()
        .skip(MAX_ENTRIES)
        .filter(|e| matches!(e.meta.kind.as_str(), "fix" | "incident"))
        .take(MAX_ENTRIES)
        .map(|e| history_item(e))
        .collect();

    let near: HashSet<&str> = ids.iter().chain(dependents.iter().map(|d| &d.id)).map(String::as_str).collect();
    let subset: Vec<Module> = modules.iter().filter(|m| near.contains(m.meta.id.as_str())).cloned().collect();
    let mut stale: Vec<StaleDoc> = stale::stale_modules(ws, &subset)
        .into_iter()
        .map(|s| StaleDoc { commits: s.commits.len(), id: s.id, updated: s.updated })
        .collect();
    stale.sort_by_key(|s| !ids.contains(&s.id));

    let risks = open_risks(ws)
        .into_iter()
        .filter_map(|risk| {
            let direct = risk.modules.iter().any(|m| ids.contains(m))
                || risk.files.iter().any(|f| paths.iter().any(|p| risk_names_file(f, p)));
            let relation = if direct {
                "touched"
            } else if risk.modules.iter().any(|m| near.contains(m.as_str())) {
                "dependent"
            } else {
                return None;
            };
            Some(RiskHit { risk, relation })
        })
        .collect();

    Ok(Impact {
        source,
        repo: ws.repo_for_dir(cwd),
        modules: touched,
        unowned: unowned.into_iter().collect(),
        dependents,
        dependents_total,
        dependents_direct,
        recent,
        fixes,
        stale,
        risks,
    })
}

// ---- report ----------------------------------------------------------------

fn summary_suffix(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!(" — {}", clip(s, 100))
    }
}

fn file_lines(files: &[String]) -> String {
    let mut out: String = files.iter().take(MAX_FILES_SHOWN).map(|f| format!("    {f}\n")).collect();
    if files.len() > MAX_FILES_SHOWN {
        out += &format!("    … {} more\n", files.len() - MAX_FILES_SHOWN);
    }
    out
}

fn history_line(e: &HistoryItem) -> String {
    let mut out = format!("- {} · {} · {}  [{}]\n", e.date.format("%Y-%m-%d"), e.kind, e.title, e.modules.join(", "));
    if let Some(r) = &e.reason {
        out += &format!("  why: {r}\n");
    }
    out
}

impl Impact {
    pub fn render(&self) -> String {
        let files = self.modules.iter().map(|m| m.files.len()).sum::<usize>() + self.unowned.len();
        let repo = self.repo.as_ref().map(|r| format!(" of `{r}`")).unwrap_or_default();
        let mut out = format!(
            "# Impact: {}{repo} — {files} file(s), {} module(s), {} dependent(s)\n",
            self.source,
            self.modules.len(),
            self.dependents_total
        );
        if files == 0 {
            return out + "\nNothing changed here. Try `--staged`, `--base <ref>`, or pass paths.\n";
        }
        if self.modules.is_empty() {
            out += "\nNo documented module owns these files. If this repo is not linked: `lore repo add <name> --path .`.\n";
        } else {
            out += "\n## Touched modules\n\n";
        }
        for m in &self.modules {
            out += &format!("- `{}` ({} file(s)){}\n", m.id, m.files.len(), summary_suffix(&m.summary));
            out += &file_lines(&m.files);
        }
        if !self.unowned.is_empty() {
            out += &format!("\nOutside any module: {}\n{}", self.unowned.len(), file_lines(&self.unowned));
        }
        if self.dependents_total > 0 {
            out += &format!(
                "\n## Dependents ({} direct, {} transitive)\n\n",
                self.dependents_direct,
                self.dependents_total - self.dependents_direct
            );
            for d in &self.dependents {
                let hops = if d.distance == 1 { "direct".to_string() } else { format!("{} hops", d.distance) };
                out += &format!("- `{}` ({hops}, via `{}`){}\n", d.id, d.via, summary_suffix(&d.summary));
            }
            if self.dependents_total > self.dependents.len() {
                out += &format!("- … {} more (`--limit N`)\n", self.dependents_total - self.dependents.len());
            }
        }
        if !self.risks.is_empty() {
            out += "\n## Open risks\n\n";
            for r in &self.risks {
                let sev = if r.risk.severity.is_empty() { "unrated" } else { r.risk.severity.as_str() };
                out += &format!("- {sev} · {} [{}]  `{}`\n", r.risk.title, r.relation, r.risk.file);
            }
        }
        if !self.stale.is_empty() {
            out += "\n## Stale docs (may be out of date; `lore refresh <id>`)\n\n";
            for s in &self.stale {
                out += &format!("- `{}`: {} commit(s) since {}\n", s.id, s.commits, s.updated.format("%Y-%m-%d"));
            }
        }
        if !self.recent.is_empty() {
            out += "\n## Recent log entries\n\n";
            out += &self.recent.iter().map(history_line).collect::<String>();
        }
        if !self.fixes.is_empty() {
            out += "\n## Earlier fixes and incidents\n\n";
            out += &self.fixes.iter().map(history_line).collect::<String>();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModuleMeta;

    fn module(id: &str, deps: &[&str]) -> Module {
        Module {
            meta: ModuleMeta {
                id: id.into(),
                depends_on: deps.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
            body: String::new(),
            file: String::new(),
        }
    }

    #[test]
    fn dependents_are_breadth_first_and_survive_cycles() {
        let mods = vec![
            module("a", &["b"]),
            module("b", &["c"]),
            module("c", &["a"]),
            module("d", &["c", "b"]),
            module("e", &[]),
        ];
        let found = dependents_of(&mods, &["c".to_string()]);
        let got: Vec<(&str, usize, &str)> = found.iter().map(|d| (d.id.as_str(), d.distance, d.via.as_str())).collect();
        assert_eq!(got, vec![("b", 1, "c"), ("d", 1, "c"), ("a", 2, "b")]);
    }

    #[test]
    fn risk_file_matching() {
        assert!(risk_names_file("nectra_back/src/a.ts:109", "C:/p/nectra/nectra_back/src/a.ts"));
        assert!(risk_names_file("src/a.ts", "C:\\p\\src\\a.ts"));
        assert!(!risk_names_file("rc/a.ts", "C:/p/src/a.ts"));
        assert!(!risk_names_file("", "C:/p/src/a.ts"));
    }

    #[test]
    fn section_stops_at_the_next_heading() {
        let body = "# T\n\n## Request\n\nask\n\n## Reason\n\nfirst\nsecond\n\n## Changes\n\nx\n";
        assert_eq!(section(body, "Reason").as_deref(), Some("first second"));
        assert_eq!(section(body, "Notes"), None);
    }

    #[test]
    fn risks_are_read_tolerantly() {
        let tmp = std::env::temp_dir().join(format!("lore-impact-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ws = Workspace::init(&tmp, "t", "").unwrap();
        assert!(open_risks(&ws).is_empty(), "no risks dir");
        let dir = ws.root.join("risks");
        std::fs::create_dir_all(&dir).unwrap();
        let w = |n: &str, s: &str| std::fs::write(dir.join(n), s).unwrap();
        w("README.md", "# Risks\n\nNo frontmatter here.\n");
        w("broken.md", "---\n: : :\n  - [\n---\n");
        w("fixed.md", "---\ntitle: Gone\nseverity: critical\nstatus: fixed\n---\n");
        w("low.md", "---\ntitle: Small\nseverity: low\nstatus: open\n---\n");
        w("big.md", "---\ntitle: Big\nseverity: Critical\nstatus: open\nmodules:\n- back/a\n---\n");
        w("bare.md", "---\nsomething: else\n---\n");
        let got: Vec<(String, String)> = open_risks(&ws).into_iter().map(|r| (r.title, r.severity)).collect();
        let want = [("Big", "critical"), ("Small", "low"), ("bare", "")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
        std::fs::remove_dir_all(&tmp).ok();
    }
}
