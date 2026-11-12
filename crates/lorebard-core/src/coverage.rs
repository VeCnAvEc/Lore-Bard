//! How much of the work in the linked repos reached the log: the share of commits that some entry
//! names in its `commits`.
//!
//! Commits are counted from the first log entry on: what was committed before the project had a
//! log could not have been logged. Merge commits are left out, and a commit visible from two linked
//! checkouts of one repository counts once, for the first of them.

use crate::gitlog::RepoLoc;
use crate::ingest::{is_known, known_commits};
use crate::stats::{week_start, weeks_between};
use crate::Workspace;
use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, Serialize)]
pub struct CommitCoverage {
    /// Commits are counted from this moment on; `None` when the log is empty.
    pub since: Option<DateTime<Utc>>,
    pub total: usize,
    /// Commits some log entry refers to.
    pub logged: usize,
    pub repos: Vec<RepoCoverage>,
    /// By the week of the commit's author date, without gaps, oldest first.
    pub weeks: Vec<WeekCoverage>,
}

#[derive(Debug, Serialize)]
pub struct RepoCoverage {
    pub name: String,
    pub total: usize,
    pub logged: usize,
    /// Why the repo was not counted.
    pub skipped: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct WeekCoverage {
    pub week: NaiveDate,
    pub total: usize,
    pub logged: usize,
}

/// Counts the commits of every repo linked on this machine, over the last `days` when given.
pub fn commits(ws: &Workspace, days: Option<u32>, now: DateTime<Utc>) -> Result<CommitCoverage> {
    let entries = ws.entries()?;
    let mut out = CommitCoverage::default();
    let Some(first) = entries.iter().map(|e| e.meta.date).min() else { return Ok(out) };
    let since = days.map_or(first, |d| first.max(now - Duration::days(d as i64)));
    out.since = Some(since);
    let known = known_commits(&entries);
    let mut seen: HashSet<String> = HashSet::new();
    let mut weeks: HashMap<NaiveDate, (usize, usize)> = HashMap::new();
    for repo in &ws.manifest.repos {
        let mut row = RepoCoverage { name: repo.name.clone(), total: 0, logged: 0, skipped: None };
        let log = match ws.repo_path(&repo.name) {
            None => Err("нет локального пути".to_string()),
            Some(dir) => RepoLoc::new(&dir)
                .and_then(|loc| loc.log(&[format!("--since={}", since.to_rfc3339())], &[]))
                .map_err(|_| "не git-репозиторий".to_string()),
        };
        match log {
            Err(why) => row.skipped = Some(why),
            Ok(list) => {
                // `--since` filters on the committer date; a rebased old commit is not new work.
                for c in list.into_iter().filter(|c| c.date >= since && seen.insert(c.sha.clone())) {
                    let logged = is_known(&c.sha, &known);
                    row.total += 1;
                    row.logged += usize::from(logged);
                    let w = weeks.entry(week_start(c.date)).or_default();
                    w.0 += 1;
                    w.1 += usize::from(logged);
                }
            }
        }
        out.total += row.total;
        out.logged += row.logged;
        out.repos.push(row);
    }
    out.weeks = weeks_between(since, now)
        .into_iter()
        .map(|week| {
            let (total, logged) = weeks.remove(&week).unwrap_or_default();
            WeekCoverage { week, total, logged }
        })
        .collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoSpec;
    use crate::gitlog::git;
    use crate::ingest::tests::{commit, fixture};
    use crate::model::NewEntry;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn counts_commits_since_the_first_entry_and_matches_short_shas() {
        // The fixture's own commit is from January, before the log starts.
        let (mut ws, mono) = fixture("coverage");
        let now = t("2026-03-20T00:00:00Z");
        assert_eq!(commits(&ws, None, now).unwrap().total, 0, "an empty log has nothing to cover");

        commit(&mono, "back/a.ts", "feat: logged", "ann", "2026-03-03T10:00:00+00:00");
        let logged = git(&mono, &["rev-parse", "--short", "HEAD"]).unwrap().trim().to_string();
        commit(&mono, "back/b.ts", "fix: forgotten", "ann", "2026-03-04T10:00:00+00:00");
        // Outside the linked subdirectory: not this repo's work.
        commit(&mono, "front/d.ts", "feat: other", "ann", "2026-03-05T10:00:00+00:00");
        commit(&mono, "back/c.ts", "fix: later", "ann", "2026-03-17T10:00:00+00:00");
        ws.add_entry(NewEntry {
            title: "logged".into(),
            kind: "feature".into(),
            commits: vec![logged],
            date: Some(t("2026-03-02T00:00:00Z")),
            ..Default::default()
        })
        .unwrap();
        // A second checkout of the same repository and a repo that is not linked here.
        let spec = |name: &str| RepoSpec { name: name.into(), url: None, stack: vec![], description: String::new() };
        ws.add_repo(spec("back-again"), Some(&mono.join("back"))).unwrap();
        ws.add_repo(spec("ghost"), None).unwrap();

        let c = commits(&ws, None, now).unwrap();
        assert_eq!((c.total, c.logged), (3, 1));
        let rows: Vec<(&str, usize, usize, bool)> =
            c.repos.iter().map(|r| (r.name.as_str(), r.total, r.logged, r.skipped.is_some())).collect();
        assert_eq!(rows, vec![("back", 3, 1, false), ("back-again", 0, 0, false), ("ghost", 0, 0, true)]);
        let weeks: Vec<(String, usize, usize)> =
            c.weeks.iter().map(|w| (w.week.to_string(), w.total, w.logged)).collect();
        assert_eq!(weeks, vec![("2026-03-02".into(), 2, 1), ("2026-03-09".into(), 0, 0), ("2026-03-16".into(), 1, 0)]);
        // The window cuts the older two off.
        let recent = commits(&ws, Some(7), now).unwrap();
        assert_eq!((recent.total, recent.logged), (1, 0));
    }
}
