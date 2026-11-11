//! `lore ingest`: turns new commits of a linked repo into draft log entries.
//! The last processed commit per repo is kept in `.lore-state/ingest.toml`, which is
//! committed with the context repo so every machine continues from the same point.

use crate::gitlog::{Commit, PathMap, RepoLoc};
use crate::model::{Entry, Module, NewEntry};
use crate::Workspace;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

pub const STATE_FILE: &str = ".lore-state/ingest.toml";
/// Commits taken on the first run when no `--since` is given.
pub const FIRST_RUN_LIMIT: usize = 20;
pub const DRAFT_REQUEST: &str = "_(черновик: опиши запрос)_";
const MAX_FILES: usize = 40;
/// Commits further apart than this start a new draft.
const MAX_GAP_HOURS: i64 = 3;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct IngestState {
    #[serde(default)]
    pub repos: BTreeMap<String, RepoState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoState {
    /// Last processed commit (HEAD at the time of the last ingest).
    pub last: String,
    pub at: DateTime<Utc>,
}

impl IngestState {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(STATE_FILE);
        if !path.is_file() {
            return Ok(Self::default());
        }
        toml::from_str(&std::fs::read_to_string(&path)?).with_context(|| format!("parse {}", path.display()))
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = root.join(STATE_FILE);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct Options {
    /// A date (`2026-10-01`, RFC 3339) or a commit: ingest what came after it.
    pub since: Option<String>,
    /// Max number of commits to look at.
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Group {
    /// Oldest first.
    pub commits: Vec<Commit>,
    pub modules: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub repo: String,
    pub head: String,
    /// How the commit range was chosen, for the user.
    pub range: String,
    /// Commits skipped because an entry already references them.
    pub skipped: usize,
    pub groups: Vec<Group>,
}

/// `feat(x)!: subject` -> (Some("feat"), "subject").
fn split_conventional(subject: &str) -> (Option<String>, &str) {
    if let Some((head, rest)) = subject.split_once(':') {
        let ty = head.split('(').next().unwrap_or("").trim_end_matches('!');
        if !ty.is_empty() && ty.len() <= 12 && ty.chars().all(|c| c.is_ascii_alphabetic()) && !head.contains(' ') {
            return (Some(ty.to_lowercase()), rest.trim());
        }
    }
    (None, subject.trim())
}

/// Entry kind for a conventional-commit type.
pub fn kind_of(subject: &str) -> &'static str {
    match split_conventional(subject).0.as_deref() {
        Some("feat" | "feature") => "feature",
        Some("fix" | "hotfix") => "fix",
        Some("refactor" | "chore" | "perf") => "refactor",
        _ => "note",
    }
}

impl Group {
    pub fn kind(&self) -> &'static str {
        let kinds: Vec<&str> = self.commits.iter().map(|c| kind_of(&c.subject)).collect();
        ["feature", "fix", "refactor"].into_iter().find(|k| kinds.contains(k)).unwrap_or("note")
    }

    pub fn title(&self) -> String {
        let subject = &self.commits[0].subject;
        let stripped = split_conventional(subject).1;
        let title = if stripped.is_empty() { subject.as_str() } else { stripped };
        let mut chars = title.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
    }

    fn dirs(&self) -> BTreeSet<&str> {
        self.files.iter().map(|f| f.rsplit_once('/').map_or("", |(d, _)| d)).collect()
    }

    /// Same author, same day, close in time, and most of the commit's modules (or, without
    /// modules, one of its directories) already in the group.
    fn accepts(&self, c: &Commit, mods: &BTreeSet<String>) -> bool {
        let last = self.commits.last().unwrap();
        if last.author != c.author || last.day != c.day || c.date - last.date > chrono::Duration::hours(MAX_GAP_HOURS) {
            return false;
        }
        if !mods.is_empty() {
            let shared = self.modules.iter().filter(|m| mods.contains(*m)).count();
            return shared * 2 >= mods.len();
        }
        let dirs = self.dirs();
        c.files.iter().any(|f| dirs.contains(f.rsplit_once('/').map_or("", |(d, _)| d)))
    }

    pub fn to_entry(&self) -> NewEntry {
        let mut changes: Vec<String> = self.commits.iter().map(|c| format!("- `{}` {}", c.short, c.subject)).collect();
        changes.push(String::new());
        changes.push("Files:".into());
        changes.extend(self.files.iter().take(MAX_FILES).map(|f| format!("- `{f}`")));
        if self.files.len() > MAX_FILES {
            changes.push(format!("- … и ещё {}", self.files.len() - MAX_FILES));
        }
        let last = self.commits.last().unwrap();
        NewEntry {
            title: self.title(),
            kind: self.kind().into(),
            modules: self.modules.clone(),
            request: DRAFT_REQUEST.into(),
            changes: changes.join("\n"),
            author: Some(last.author.clone()),
            commits: self.commits.iter().map(|c| c.short.clone()).collect(),
            tags: vec!["draft".into(), "ingested".into()],
            date: Some(last.date),
            ..Default::default()
        }
    }
}

/// Groups commits (oldest first) into drafts.
pub fn group(commits: Vec<Commit>, map: &PathMap) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for c in commits {
        let mods: BTreeSet<String> = c.files.iter().filter_map(|f| map.module_of(f)).map(String::from).collect();
        let g = match groups.iter_mut().rev().take_while(|g| g.commits[0].day == c.day).find(|g| g.accepts(&c, &mods)) {
            Some(g) => g,
            None => {
                groups.push(Group { commits: vec![], modules: vec![], files: vec![] });
                groups.last_mut().unwrap()
            }
        };
        let mut all: BTreeSet<String> = g.modules.drain(..).collect();
        all.extend(mods);
        g.modules = all.into_iter().collect();
        for f in &c.files {
            if !g.files.contains(f) {
                g.files.push(f.clone());
            }
        }
        g.commits.push(c);
    }
    groups
}

/// Every commit sha referenced by an entry, lowercased.
pub fn known_commits(entries: &[Entry]) -> HashSet<String> {
    entries
        .iter()
        .flat_map(|e| e.meta.commits.iter().map(|c| c.trim().to_lowercase()))
        .filter(|c| c.len() >= 4)
        .collect()
}

/// Whether a full sha is referenced by any (possibly abbreviated) known sha.
pub fn is_known(sha: &str, known: &HashSet<String>) -> bool {
    let sha = sha.to_lowercase();
    (4..=sha.len()).any(|n| known.contains(&sha[..n]))
}

/// A `--since` value for git. A bare date means its local midnight (git alone would
/// take the current time of day).
fn parse_since_date(s: &str) -> Option<String> {
    if chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok() {
        Some(format!("{s} 00:00:00"))
    } else {
        DateTime::parse_from_rfc3339(s).is_ok().then(|| s.to_string())
    }
}

/// Works out what `lore ingest` would create for `repo`, without writing anything.
pub fn plan(ws: &Workspace, repo: &str, opts: &Options) -> Result<Plan> {
    let loc = locate(ws, repo)?;
    let state = IngestState::load(&ws.root)?;
    let mut args: Vec<String> = Vec::new();
    let range = if let Some(since) = opts.since.as_deref() {
        if let Some(d) = parse_since_date(since) {
            args.push(format!("--since={d}"));
            format!("since {d}")
        } else {
            let sha = loc
                .resolve_commit(since)
                .with_context(|| format!("`{since}` is neither a date (YYYY-MM-DD) nor a commit"))?;
            args.push(format!("{sha}..HEAD"));
            format!("after {since}")
        }
    } else if let Some(st) = state.repos.get(repo) {
        let sha = loc
            .resolve_commit(&st.last)
            .with_context(|| format!("last ingested commit {} of `{repo}` not found — pass --since", st.last))?;
        args.push(format!("{sha}..HEAD"));
        format!("after {}", &st.last[..st.last.len().min(10)])
    } else {
        let n = opts.limit.unwrap_or(FIRST_RUN_LIMIT);
        format!("first run: last {n} commits (use --since <date|sha> for more)")
    };
    if let Some(n) = opts.limit.or(if args.is_empty() { Some(FIRST_RUN_LIMIT) } else { None }) {
        args.push(format!("-n{n}"));
    }
    let mut commits = loc.log(&args, &[])?;
    commits.reverse();
    let known = known_commits(&ws.entries()?);
    let before = commits.len();
    commits.retain(|c| !is_known(&c.sha, &known));
    let modules = ws.modules()?;
    let mods: Vec<&Module> = modules.iter().filter(|m| m.meta.repo.as_deref() == Some(repo)).collect();
    let map = PathMap::new(&loc, &mods);
    Ok(Plan {
        repo: repo.into(),
        head: loc.head()?,
        range,
        skipped: before - commits.len(),
        groups: group(commits, &map),
    })
}

/// Writes the drafts and moves the repo's ingest marker to the planned HEAD.
pub fn apply(ws: &Workspace, plan: &Plan) -> Result<Vec<Entry>> {
    let entries = plan.groups.iter().map(|g| ws.add_entry(g.to_entry())).collect::<Result<Vec<_>>>()?;
    let mut state = IngestState::load(&ws.root)?;
    state.repos.insert(plan.repo.clone(), RepoState { last: plan.head.clone(), at: Utc::now().trunc_subsecs(0) });
    state.save(&ws.root)?;
    Ok(entries)
}

/// Work in a repo that the log does not cover yet.
#[derive(Debug, Serialize)]
pub struct Unlogged {
    pub repo: String,
    /// Commits newer than the latest entry about this repo and not referenced by any entry.
    pub commits: Vec<Commit>,
    /// Uncommitted files modified after that entry.
    pub dirty: Vec<String>,
}

/// What changed in `repo` after the latest entry touching its modules (and after `after`,
/// e.g. the session start). `None` when everything is logged.
pub fn unlogged(ws: &Workspace, repo: &str, after: Option<DateTime<Utc>>) -> Result<Option<Unlogged>> {
    unlogged_in(ws, repo, None, after)
}

/// [`unlogged`], looking at another checkout of `repo` than the linked one — a git worktree
/// (see [`Workspace::checkout_for_dir`]).
pub fn unlogged_in(
    ws: &Workspace,
    repo: &str,
    checkout: Option<&Path>,
    after: Option<DateTime<Utc>>,
) -> Result<Option<Unlogged>> {
    let loc = match checkout {
        Some(dir) if ws.repo(repo).is_some() => {
            RepoLoc::new(dir).with_context(|| format!("{} is not a git checkout", dir.display()))?
        }
        _ => locate(ws, repo)?,
    };
    let modules = ws.modules()?;
    let ids: HashSet<&str> =
        modules.iter().filter(|m| m.meta.repo.as_deref() == Some(repo)).map(|m| m.meta.id.as_str()).collect();
    let prefix = format!("{repo}/");
    let entries = ws.entries()?;
    let last_logged = entries
        .iter()
        .filter(|e| e.meta.modules.iter().any(|m| ids.contains(m.as_str()) || m.starts_with(&prefix)))
        .map(|e| e.meta.date)
        .max();
    let floor = last_logged.max(after);
    let known = known_commits(&entries);
    let mut args = vec!["-n50".to_string()];
    if let Some(f) = floor {
        args.push(format!("--since={}", f.to_rfc3339()));
    }
    let commits: Vec<Commit> = loc
        .log(&args, &[])?
        .into_iter()
        .filter(|c| floor.is_none_or(|f| c.committed > f) && !is_known(&c.sha, &known))
        .collect();
    let dirty: Vec<String> = loc
        .dirty_files()?
        .into_iter()
        .filter(|f| {
            let mtime = std::fs::metadata(loc.top.join(f)).and_then(|m| m.modified()).ok().map(DateTime::<Utc>::from);
            match (floor, mtime) {
                (None, _) => true,
                (Some(fl), Some(t)) => t > fl,
                (Some(_), None) => false,
            }
        })
        .collect();
    Ok((!commits.is_empty() || !dirty.is_empty()).then(|| Unlogged { repo: repo.into(), commits, dirty }))
}

fn locate(ws: &Workspace, repo: &str) -> Result<RepoLoc> {
    if ws.repo(repo).is_none() {
        bail!("unknown repo `{repo}`");
    }
    let dir = ws
        .repo_path(repo)
        .with_context(|| format!("repo `{repo}` has no local path on this machine (`lore repo path {repo} <dir>`)"))?;
    RepoLoc::new(&dir).with_context(|| format!("{} is not a git checkout", dir.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::RepoSpec;
    use crate::model::ModulePatch;
    use std::path::PathBuf;
    use std::process::Command;

    pub fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lore-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    pub fn commit(dir: &Path, file: &str, msg: &str, author: &str, date: &str) {
        let p = dir.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let old = std::fs::read_to_string(&p).unwrap_or_default();
        std::fs::write(&p, old + msg + "\n").unwrap();
        sh(dir, &["add", "-A"]);
        let ok = Command::new("git")
            .args([
                "-c",
                "core.autocrlf=false",
                "commit",
                "-q",
                "-m",
                msg,
                "--author",
                &format!("{author} <{author}@x>"),
            ])
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@x")
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }

    /// A monorepo with `back/` linked as repo `back` and module `back/billing`.
    pub fn fixture(name: &str) -> (Workspace, PathBuf) {
        let base = tmp(name);
        let mono = base.join("mono");
        std::fs::create_dir_all(mono.join("back")).unwrap();
        sh(&mono, &["init", "-q"]);
        let mut ws = Workspace::init(&base.join("ctx"), "t", "").unwrap();
        ws.add_repo(RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() }, None)
            .unwrap();
        commit(&mono, "back/src/modules/billing/a.ts", "chore: init", "ann", "2026-01-01T10:00:00+00:00");
        ws.set_repo_path("back", &mono.join("back")).unwrap();
        ws.upsert_module(ModulePatch {
            id: "back/billing".into(),
            paths: Some(vec!["src/modules/billing".into()]),
            ..Default::default()
        })
        .unwrap();
        (ws, mono)
    }

    #[test]
    fn conventional_kinds() {
        assert_eq!(kind_of("feat(api)!: x"), "feature");
        assert_eq!(kind_of("fix: x"), "fix");
        assert_eq!(kind_of("chore: x"), "refactor");
        assert_eq!(kind_of("docs: x"), "note");
        assert_eq!(kind_of("Merge stuff: x y"), "note");
        assert_eq!(split_conventional("feat(x): add y").1, "add y");
    }

    #[test]
    fn known_sha_prefixes() {
        let known: HashSet<String> = ["abc1234".to_string()].into();
        assert!(is_known("abc1234ffff", &known));
        assert!(!is_known("abd1234ffff", &known));
    }

    #[test]
    fn ingests_monorepo_subdir_incrementally() {
        let (ws, mono) = fixture("ingest");
        commit(
            &mono,
            "back/src/modules/billing/b.ts",
            "feat(billing): add invoices",
            "ann",
            "2026-02-01T10:00:00+00:00",
        );
        commit(&mono, "back/src/modules/billing/dto/c.ts", "fix: invoice dto", "ann", "2026-02-01T11:00:00+00:00");
        commit(&mono, "back/src/other/d.ts", "fix: other thing", "bob", "2026-02-01T12:00:00+00:00");
        commit(&mono, "front/x.ts", "feat: front only", "ann", "2026-02-01T13:00:00+00:00");

        // First run without --since takes the last N commits only.
        let p = plan(&ws, "back", &Options { limit: Some(3), ..Default::default() }).unwrap();
        assert_eq!(p.groups.len(), 2, "{:#?}", p.groups);
        let g = &p.groups[0];
        assert_eq!(g.commits.len(), 2);
        assert_eq!(g.kind(), "feature");
        assert_eq!(g.title(), "Add invoices");
        assert_eq!(g.modules, vec!["back/billing"]);
        assert!(p.groups[1].modules.is_empty());
        let e = g.to_entry();
        assert_eq!(e.tags, vec!["draft", "ingested"]);
        assert_eq!(e.date.unwrap().to_rfc3339(), "2026-02-01T11:00:00+00:00");
        assert!(e.changes.contains("fix: invoice dto"));

        // An agent already logged one commit by hand: it is skipped.
        let short = p.groups[1].commits[0].short.clone();
        ws.add_entry(NewEntry { title: "manual".into(), commits: vec![short], ..Default::default() }).unwrap();
        let p = plan(&ws, "back", &Options { since: Some("2026-01-15".into()), ..Default::default() }).unwrap();
        assert_eq!(p.skipped, 1);
        assert_eq!(p.groups.len(), 1);

        let written = apply(&ws, &p).unwrap();
        assert_eq!(written.len(), 1);
        assert!(ws.root.join(STATE_FILE).is_file());
        // Nothing new after the marker.
        assert!(plan(&ws, "back", &Options::default()).unwrap().groups.is_empty());
        commit(&mono, "back/src/modules/billing/a.ts", "refactor: tidy", "ann", "2026-03-01T10:00:00+00:00");
        let p = plan(&ws, "back", &Options::default()).unwrap();
        assert_eq!(p.groups.len(), 1);
        assert_eq!(p.groups[0].kind(), "refactor");
    }

    #[test]
    fn linked_worktrees_belong_to_the_repo() {
        let (ws, mono) = fixture("worktree");
        let wt = mono.parent().unwrap().join("wt");
        sh(&mono, &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()]);
        let wt = dunce::canonicalize(&wt).unwrap();

        let found = ws.checkout_for_dir(&wt.join("back/src/modules/billing")).expect("worktree of `back`");
        assert_eq!(found, ("back".to_string(), wt.join("back")));
        assert_eq!(ws.repo_for_dir(&wt), None, "the monorepo root is outside the linked `back/`");
        let main = dunce::canonicalize(mono.join("back")).unwrap();
        assert_eq!(ws.checkout_for_dir(&mono.join("back/src")), Some(("back".to_string(), main)));

        // Files of the worktree map to the modules of the main checkout.
        let modules = ws.modules().unwrap();
        let map = crate::focus::PathMap::new(&ws, &modules);
        let owner = |p: &str| map.owner(&wt.join(p)).map(|o| o.module.meta.id.clone());
        assert_eq!(owner("back/src/modules/billing/a.ts").as_deref(), Some("back/billing"));
        assert_eq!(owner("back/src/modules/billing/not-yet-written.ts").as_deref(), Some("back/billing"));
        assert_eq!(owner("back/src/other.ts"), None);

        // Work committed on the worktree's branch is seen there, not in the main checkout.
        let now = Utc::now();
        ws.add_entry(NewEntry {
            title: "logged".into(),
            modules: vec!["back/billing".into()],
            date: Some(now - chrono::Duration::seconds(60)),
            ..Default::default()
        })
        .unwrap();
        commit(&wt, "back/src/modules/billing/b.ts", "feat: on a branch", "ann", &now.to_rfc3339());
        assert!(unlogged(&ws, "back", None).unwrap().is_none());
        let u = unlogged_in(&ws, "back", Some(&wt.join("back")), None).unwrap().expect("worktree commit");
        assert_eq!(u.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["feat: on a branch"]);
    }

    #[test]
    fn detects_unlogged_work() {
        let (ws, mono) = fixture("unlogged");
        let secs = |s: i64| Utc::now() + chrono::Duration::seconds(s);
        commit(&mono, "back/src/modules/billing/b.ts", "feat: b", "ann", &secs(-120).to_rfc3339());
        let u = unlogged(&ws, "back", None).unwrap().expect("unlogged commits");
        assert_eq!(u.commits.len(), 2);
        // The session started after these commits: nothing new in this session.
        assert!(unlogged(&ws, "back", Some(secs(-90))).unwrap().is_none());

        ws.add_entry(NewEntry {
            title: "logged".into(),
            modules: vec!["back/billing".into()],
            date: Some(secs(-60)),
            ..Default::default()
        })
        .unwrap();
        assert!(unlogged(&ws, "back", None).unwrap().is_none());
        // Uncommitted edits after the latest entry count.
        std::fs::write(mono.join("back/new.ts"), "x").unwrap();
        let u = unlogged(&ws, "back", None).unwrap().expect("dirty file");
        assert_eq!((u.commits.len(), u.dirty.clone()), (0, vec!["back/new.ts".to_string()]));
    }
}
