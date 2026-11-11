//! Read-only git plumbing over linked code repos: commit logs with touched files,
//! and mapping of touched paths to module ids. Works for repos that are
//! subdirectories of a monorepo: paths are always relative to the git toplevel.

use crate::model::Module;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct Commit {
    pub sha: String,
    pub short: String,
    /// Author date.
    pub date: DateTime<Utc>,
    /// Committer date (what `--since` filters on).
    pub committed: DateTime<Utc>,
    /// Author date's calendar day in the author's own timezone.
    pub day: chrono::NaiveDate,
    pub author: String,
    pub subject: String,
    /// Touched files, relative to the git toplevel.
    pub files: Vec<String>,
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(["-c", "core.quotepath=off", "-c", "log.showSignature=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .context("failed to run git — is it installed?")?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Where a repo checkout sits inside its git repository.
#[derive(Debug, Clone)]
pub struct RepoLoc {
    /// The checkout dir (may be a monorepo subdirectory).
    pub dir: PathBuf,
    pub top: PathBuf,
    /// `dir` relative to `top`, `/`-separated, without trailing slash ("" at the toplevel).
    pub prefix: String,
}

impl RepoLoc {
    pub fn new(dir: &Path) -> Result<Self> {
        let out = git(dir, &["rev-parse", "--show-toplevel", "--show-prefix"])?;
        let mut lines = out.lines();
        let top = lines.next().unwrap_or_default().trim().to_string();
        let prefix = lines.next().unwrap_or_default().trim().trim_end_matches('/').to_string();
        Ok(Self { dir: dir.to_path_buf(), top: PathBuf::from(top), prefix })
    }

    /// Resolves a module `paths` entry to a toplevel-relative path. Module paths may be
    /// written relative to the checkout dir (`src/x`) or to the git toplevel (`back/src/x`).
    pub fn resolve(&self, path: &str) -> String {
        let p = path.trim().replace('\\', "/").trim_start_matches("./").trim_matches('/').to_string();
        if self.prefix.is_empty() || p == self.prefix || p.starts_with(&format!("{}/", self.prefix)) {
            return p;
        }
        let under = format!("{}/{p}", self.prefix);
        if !self.top.join(&under).exists() && self.top.join(&p).exists() {
            return p;
        }
        under
    }

    /// `git log` limited to this checkout dir (and optional extra toplevel-relative paths).
    pub fn log(&self, range: &[String], paths: &[String]) -> Result<Vec<Commit>> {
        let mut args: Vec<String> = vec![
            "log".into(),
            "--no-merges".into(),
            "--name-only".into(),
            "--format=%x1e%H%x1f%h%x1f%aI%x1f%cI%x1f%an%x1f%s".into(),
        ];
        args.extend(range.iter().cloned());
        args.push("--".into());
        if paths.is_empty() {
            args.push(".".into());
        } else {
            args.extend(paths.iter().map(|p| format!(":(top){p}")));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        parse_log(&git(&self.dir, &refs)?)
    }

    pub fn head(&self) -> Result<String> {
        Ok(git(&self.dir, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Full sha of a commit-ish, if it exists.
    pub fn resolve_commit(&self, rev: &str) -> Option<String> {
        git(&self.dir, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Uncommitted changes inside the checkout dir (toplevel-relative paths).
    pub fn dirty_files(&self) -> Result<Vec<String>> {
        let out = git(&self.dir, &["status", "--porcelain", "--", "."])?;
        Ok(out
            .lines()
            .filter(|l| l.len() > 3)
            .map(|l| {
                let p = &l[3..];
                p.rsplit(" -> ").next().unwrap_or(p).trim_matches('"').to_string()
            })
            .collect())
    }
}

/// A linked git worktree (`git worktree add`): a second checkout of a repository, living outside
/// the directory the project links.
#[derive(Debug, Clone)]
pub struct Worktree {
    /// Toplevel of the worktree.
    pub top: PathBuf,
    /// Toplevel of the repository's main checkout.
    pub main_top: PathBuf,
    /// The inspected dir relative to `top`.
    pub prefix: PathBuf,
}

impl Worktree {
    /// The worktree `dir` lies in; `None` for a main checkout, a bare repository or no repository.
    pub fn of(dir: &Path) -> Option<Self> {
        let out = git(dir, &["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"]).ok()?;
        let mut lines = out.lines().map(str::trim);
        let (git_dir, common) = (PathBuf::from(lines.next()?), PathBuf::from(lines.next()?));
        if git_dir == common || common.file_name()? != ".git" {
            return None;
        }
        let top = git(dir, &["rev-parse", "--show-toplevel"]).ok()?;
        let top = dunce::canonicalize(top.trim()).ok()?;
        let prefix = dunce::canonicalize(dir).ok()?.strip_prefix(&top).ok()?.to_path_buf();
        Some(Self { top, main_top: dunce::canonicalize(common.parent()?).ok()?, prefix })
    }

    /// Where the inspected dir is in the main checkout (it may not exist there).
    pub fn dir_in_main(&self) -> PathBuf {
        self.main_top.join(&self.prefix)
    }

    /// The worktree's copy of a path of the main checkout.
    pub fn counterpart(&self, main_path: &Path) -> Option<PathBuf> {
        Some(self.top.join(main_path.strip_prefix(&self.main_top).ok()?))
    }
}

pub fn parse_log(out: &str) -> Result<Vec<Commit>> {
    let mut commits = Vec::new();
    for rec in out.split('\u{1e}').filter(|r| !r.trim().is_empty()) {
        let mut lines = rec.lines();
        let header = lines.next().unwrap_or_default();
        let f: Vec<&str> = header.split('\u{1f}').collect();
        if f.len() < 6 {
            bail!("unexpected git log line: {header}");
        }
        let date = DateTime::parse_from_rfc3339(f[2]).with_context(|| format!("bad date {}", f[2]))?;
        let committed = DateTime::parse_from_rfc3339(f[3]).with_context(|| format!("bad date {}", f[3]))?;
        commits.push(Commit {
            sha: f[0].to_string(),
            short: f[1].to_string(),
            date: date.with_timezone(&Utc),
            committed: committed.with_timezone(&Utc),
            day: date.date_naive(),
            author: f[4].to_string(),
            subject: f[5..].join("\u{1f}"),
            files: lines.map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect(),
        });
    }
    Ok(commits)
}

/// True if a toplevel-relative `file` lies under the resolved module path `root`.
pub fn path_under(file: &str, root: &str) -> bool {
    !root.is_empty() && (file == root || file.strip_prefix(root).is_some_and(|r| r.starts_with('/')))
}

/// Maps touched files to module ids: each file goes to the module with the longest
/// matching path. Files no module covers map to nothing.
pub struct PathMap {
    /// (resolved path, module id), longest path first.
    roots: Vec<(String, String)>,
}

impl PathMap {
    pub fn new(loc: &RepoLoc, modules: &[&Module]) -> Self {
        let mut roots: Vec<(String, String)> = modules
            .iter()
            .flat_map(|m| m.meta.paths.iter().map(|p| (loc.resolve(p), m.meta.id.clone())))
            .filter(|(p, _)| !p.is_empty())
            .collect();
        roots.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.1.cmp(&b.1)));
        Self { roots }
    }

    pub fn module_of(&self, file: &str) -> Option<&str> {
        self.roots.iter().find(|(p, _)| path_under(file, p)).map(|(_, id)| id.as_str())
    }

    pub fn paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self.roots.iter().map(|(p, _)| p.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_records() {
        let out = "\u{1e}abc123\u{1f}abc\u{1f}2026-10-29T08:31:38+03:00\u{1f}2026-10-29T09:00:00+03:00\u{1f}Ann\u{1f}feat(x): add y\n\nback/src/a.ts\nback/src/b.ts\n\
                   \u{1e}def456\u{1f}def\u{1f}2026-10-28T23:30:00-02:00\u{1f}2026-10-28T23:30:00-02:00\u{1f}Bob\u{1f}fix: z\n\nREADME.md\n";
        let c = parse_log(out).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].files, vec!["back/src/a.ts", "back/src/b.ts"]);
        assert_eq!(c[0].subject, "feat(x): add y");
        assert_eq!(c[1].day.to_string(), "2026-10-28");
        assert_eq!(c[1].date.to_rfc3339(), "2026-10-29T01:30:00+00:00");
    }

    #[test]
    fn path_matching() {
        assert!(path_under("back/src/modules/billing/x.ts", "back/src/modules/billing"));
        assert!(path_under("back/a.md", "back/a.md"));
        assert!(!path_under("back/src/modules/billing-core/x.ts", "back/src/modules/billing"));
    }

    #[test]
    fn resolves_module_paths_against_prefix() {
        let loc = RepoLoc { dir: PathBuf::from("."), top: PathBuf::from("/nonexistent"), prefix: "back".into() };
        assert_eq!(loc.resolve("back/src/x"), "back/src/x");
        assert_eq!(loc.resolve("src/x/"), "back/src/x");
        let top = RepoLoc { prefix: String::new(), ..loc };
        assert_eq!(top.resolve("./src/x"), "src/x");
    }
}
