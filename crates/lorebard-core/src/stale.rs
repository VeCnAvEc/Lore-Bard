//! Stale module docs: the code under a module's `paths` changed after the doc was updated.

use crate::gitlog::{self, Commit, PathMap, RepoLoc};
use crate::model::Module;
use crate::Workspace;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct StaleInfo {
    pub id: String,
    pub repo: String,
    /// `updated` from the frontmatter, or the fallback that was used.
    pub updated: DateTime<Utc>,
    /// Commits touching the module's paths after `updated`, newest first.
    pub commits: Vec<Commit>,
}

impl StaleInfo {
    pub fn is_stale(&self) -> bool {
        !self.commits.is_empty()
    }
}

/// Last commit date of every file under `modules/` in the context repo (empty if not a git repo).
fn context_commit_dates(root: &Path) -> HashMap<String, DateTime<Utc>> {
    let mut out = HashMap::new();
    let Ok(log) = gitlog::git(root, &["log", "--relative", "--name-only", "--format=%x1e%cI", "--", "modules"]) else {
        return out;
    };
    for rec in log.split('\u{1e}') {
        let mut lines = rec.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(date) = lines.next().and_then(|d| DateTime::parse_from_rfc3339(d).ok()) else { continue };
        for f in lines {
            out.entry(f.to_string()).or_insert(date.with_timezone(&Utc));
        }
    }
    out
}

/// When a module doc was last updated: frontmatter `updated`, else its last commit in the
/// context repo, else the file mtime.
fn updated_at(ws: &Workspace, m: &Module, ctx: &HashMap<String, DateTime<Utc>>) -> Option<DateTime<Utc>> {
    m.meta.updated.or_else(|| ctx.get(&m.file).copied()).or_else(|| {
        let mtime = std::fs::metadata(ws.root.join(&m.file)).and_then(|md| md.modified()).ok()?;
        Some(DateTime::<Utc>::from(mtime))
    })
}

/// Freshness of every module whose repo is linked on this machine and that has `paths`.
/// Repos that cannot be read with git are skipped.
pub fn check(ws: &Workspace, modules: &[Module]) -> HashMap<String, StaleInfo> {
    let ctx = context_commit_dates(&ws.root);
    let mut out = HashMap::new();
    for repo in &ws.manifest.repos {
        let Some(loc) = ws.repo_path(&repo.name).and_then(|p| RepoLoc::new(&p).ok()) else { continue };
        let mods: Vec<(&Module, DateTime<Utc>)> = modules
            .iter()
            .filter(|m| m.meta.repo.as_deref() == Some(repo.name.as_str()) && !m.meta.paths.is_empty())
            .filter_map(|m| Some((m, updated_at(ws, m, &ctx)?)))
            .collect();
        let Some(since) = mods.iter().map(|(_, d)| *d).min() else { continue };
        let all: Vec<&Module> = mods.iter().map(|(m, _)| *m).collect();
        let pathspecs = PathMap::new(&loc, &all).paths();
        let Ok(commits) = loc.log(&[format!("--since={}", since.to_rfc3339())], &pathspecs) else { continue };
        for (m, updated) in mods {
            let roots: Vec<String> = m.meta.paths.iter().map(|p| loc.resolve(p)).collect();
            let touching = commits
                .iter()
                .filter(|c| {
                    c.committed > updated && c.files.iter().any(|f| roots.iter().any(|r| gitlog::path_under(f, r)))
                })
                .cloned()
                .collect();
            out.insert(
                m.meta.id.clone(),
                StaleInfo { id: m.meta.id.clone(), repo: repo.name.clone(), updated, commits: touching },
            );
        }
    }
    out
}

/// Only the stale modules, most outdated first.
pub fn stale_modules(ws: &Workspace, modules: &[Module]) -> Vec<StaleInfo> {
    let mut v: Vec<StaleInfo> = check(ws, modules).into_values().filter(StaleInfo::is_stale).collect();
    v.sort_by(|a, b| b.commits.len().cmp(&a.commits.len()).then_with(|| a.id.cmp(&b.id)));
    v
}
