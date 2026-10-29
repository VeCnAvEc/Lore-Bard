//! Insights over the change log: painful modules, activity per week, who writes what.

use crate::model::{Entry, Module, ENTRY_KINDS};
use crate::Workspace;
use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// Monday (UTC) of the week containing `t`.
pub fn week_start(t: DateTime<Utc>) -> NaiveDate {
    let d = t.date_naive();
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// Every week start from the week of `from` through the week of `to`, without gaps.
pub fn weeks_between(from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<NaiveDate> {
    let (mut w, last) = (week_start(from), week_start(to));
    let mut out = Vec::new();
    while w <= last {
        out.push(w);
        w += Duration::days(7);
    }
    out
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Count {
    /// Empty when the entry did not say (no author / agent).
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub struct WeekStat {
    pub week: NaiveDate,
    pub total: usize,
    pub kinds: BTreeMap<String, usize>,
}

#[derive(Debug, Serialize)]
pub struct ModuleStat {
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    pub fixes: usize,
    pub incidents: usize,
    pub total: usize,
    pub last_change: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct Degree {
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    /// Modules it depends on.
    pub uses: usize,
    /// Modules depending on it.
    pub used_by: usize,
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub entries: usize,
    pub modules: usize,
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
    pub kinds: Vec<Count>,
    /// From the first entry's week through the current week.
    pub weeks: Vec<WeekStat>,
    /// Modules with fixes or incidents, most painful first.
    pub painful: Vec<ModuleStat>,
    pub authors: Vec<Count>,
    pub agents: Vec<Count>,
    pub without_modules: usize,
    pub connected: Vec<Degree>,
}

const TOP: usize = 20;

pub fn build(ws: &Workspace) -> Result<Stats> {
    Ok(aggregate(&ws.modules()?, &ws.entries()?, Utc::now()))
}

fn sorted_counts(map: HashMap<String, usize>) -> Vec<Count> {
    let mut v: Vec<Count> = map.into_iter().map(|(name, count)| Count { name, count }).collect();
    v.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    v
}

pub fn aggregate(modules: &[Module], entries: &[Entry], now: DateTime<Utc>) -> Stats {
    let titles: HashMap<&str, &Module> = modules.iter().map(|m| (m.meta.id.as_str(), m)).collect();
    let describe = |id: &str| match titles.get(id) {
        Some(m) => (m.meta.title.clone(), m.meta.repo.clone()),
        None => (id.rsplit('/').next().unwrap_or(id).to_string(), id.split_once('/').map(|(r, _)| r.to_string())),
    };

    let mut kinds: HashMap<String, usize> = ENTRY_KINDS.iter().map(|k| (k.to_string(), 0)).collect();
    let mut authors = HashMap::new();
    let mut agents = HashMap::new();
    let mut per_module: HashMap<&str, ModuleStat> = HashMap::new();
    let mut per_week: HashMap<NaiveDate, WeekStat> = HashMap::new();
    let mut without_modules = 0;

    for e in entries {
        let m = &e.meta;
        *kinds.entry(m.kind.clone()).or_default() += 1;
        *authors.entry(m.author.clone().unwrap_or_default()).or_default() += 1;
        *agents.entry(m.agent.clone().unwrap_or_default()).or_default() += 1;
        let week = week_start(m.date);
        let wk = per_week.entry(week).or_insert_with(|| WeekStat { week, total: 0, kinds: BTreeMap::new() });
        wk.total += 1;
        *wk.kinds.entry(m.kind.clone()).or_default() += 1;
        if m.modules.is_empty() {
            without_modules += 1;
        }
        for id in &m.modules {
            let s = per_module.entry(id.as_str()).or_insert_with(|| {
                let (title, repo) = describe(id);
                ModuleStat { id: id.clone(), title, repo, fixes: 0, incidents: 0, total: 0, last_change: None }
            });
            s.total += 1;
            s.fixes += usize::from(m.kind == "fix");
            s.incidents += usize::from(m.kind == "incident");
            s.last_change = s.last_change.max(Some(m.date));
        }
    }

    let first = entries.iter().map(|e| e.meta.date).min();
    let last = entries.iter().map(|e| e.meta.date).max();
    let weeks = match first {
        Some(f) => weeks_between(f, now.max(last.unwrap_or(now)))
            .into_iter()
            .map(|w| per_week.remove(&w).unwrap_or(WeekStat { week: w, total: 0, kinds: BTreeMap::new() }))
            .collect(),
        None => vec![],
    };

    let mut painful: Vec<ModuleStat> = per_module.into_values().filter(|s| s.fixes + s.incidents > 0).collect();
    painful.sort_by(|a, b| {
        (b.fixes + b.incidents).cmp(&(a.fixes + a.incidents)).then(b.total.cmp(&a.total)).then_with(|| a.id.cmp(&b.id))
    });
    painful.truncate(TOP);

    let mut degree: BTreeMap<&str, (usize, usize)> = modules.iter().map(|m| (m.meta.id.as_str(), (0, 0))).collect();
    for m in modules {
        for dep in &m.meta.depends_on {
            degree.entry(m.meta.id.as_str()).or_default().0 += 1;
            degree.entry(dep.as_str()).or_default().1 += 1;
        }
    }
    let mut connected: Vec<Degree> = degree
        .into_iter()
        .filter(|(_, (o, i))| o + i > 0)
        .map(|(id, (uses, used_by))| {
            let (title, repo) = describe(id);
            Degree { id: id.to_string(), title, repo, uses, used_by }
        })
        .collect();
    connected.sort_by(|a, b| (b.uses + b.used_by).cmp(&(a.uses + a.used_by)).then(b.used_by.cmp(&a.used_by)));
    connected.truncate(TOP);

    // Known kinds in their canonical order, unknown ones after, by count.
    let mut kinds_out: Vec<Count> =
        ENTRY_KINDS.iter().map(|k| Count { name: k.to_string(), count: kinds.remove(*k).unwrap_or(0) }).collect();
    kinds_out.extend(sorted_counts(kinds));

    Stats {
        entries: entries.len(),
        modules: modules.len(),
        first,
        last,
        kinds: kinds_out,
        weeks,
        painful,
        authors: sorted_counts(authors),
        agents: sorted_counts(agents),
        without_modules,
        connected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EntryMeta, ModuleMeta};

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn entry(date: &str, kind: &str, modules: &[&str], author: Option<&str>) -> Entry {
        Entry {
            meta: EntryMeta {
                id: format!("{date}-{kind}"),
                date: t(date),
                kind: kind.into(),
                title: kind.into(),
                modules: modules.iter().map(|m| m.to_string()).collect(),
                agent: Some("claude-code".into()),
                author: author.map(String::from),
                commits: vec![],
                tags: vec![],
            },
            body: String::new(),
            file: String::new(),
        }
    }

    fn module(id: &str, deps: &[&str]) -> Module {
        Module {
            meta: ModuleMeta {
                id: id.into(),
                title: id.to_uppercase(),
                repo: id.split('/').next().map(String::from),
                depends_on: deps.iter().map(|d| d.to_string()).collect(),
                ..Default::default()
            },
            body: String::new(),
            file: String::new(),
        }
    }

    #[test]
    fn weeks_start_on_monday_utc() {
        // 2026-05-10 is a Sunday, 2026-05-11 a Monday.
        assert_eq!(week_start(t("2026-05-11T00:00:00Z")), d("2026-05-11"));
        assert_eq!(week_start(t("2026-05-10T23:59:59Z")), d("2026-05-04"));
        assert_eq!(week_start(t("2026-05-17T12:00:00Z")), d("2026-05-11"));
        // Local Monday 01:30 at +03:00 is still Sunday in UTC.
        assert_eq!(week_start(t("2026-05-11T01:30:00+03:00")), d("2026-05-04"));
        // Across a year boundary.
        assert_eq!(week_start(t("2026-01-01T10:00:00Z")), d("2025-12-29"));
    }

    #[test]
    fn weeks_are_contiguous_through_now() {
        let entries =
            [entry("2026-05-05T10:00:00Z", "fix", &["a/x"], None), entry("2026-05-20T10:00:00Z", "feature", &[], None)];
        let s = aggregate(&[], &entries, t("2026-06-02T00:00:00Z"));
        let weeks: Vec<_> = s.weeks.iter().map(|w| (w.week, w.total)).collect();
        assert_eq!(
            weeks,
            vec![
                (d("2026-05-04"), 1),
                (d("2026-05-11"), 0),
                (d("2026-05-18"), 1),
                (d("2026-05-25"), 0),
                (d("2026-06-01"), 0)
            ]
        );
        assert_eq!(s.weeks[0].kinds.get("fix"), Some(&1));
        assert!(aggregate(&[], &[], t("2026-06-02T00:00:00Z")).weeks.is_empty());
    }

    #[test]
    fn counts_kinds_authors_and_orphans() {
        let entries = [
            entry("2026-05-05T10:00:00Z", "fix", &["a/x"], Some("ann")),
            entry("2026-05-06T10:00:00Z", "fix", &["a/x", "a/y"], Some("ann")),
            entry("2026-05-07T10:00:00Z", "incident", &["a/y"], None),
            entry("2026-05-08T10:00:00Z", "chore", &[], Some("bob")),
            entry("2026-05-09T10:00:00Z", "feature", &["a/y"], Some("bob")),
        ];
        let s = aggregate(&[], &entries, t("2026-05-10T00:00:00Z"));
        let kind = |k: &str| s.kinds.iter().find(|c| c.name == k).map(|c| c.count);
        assert_eq!(
            (kind("fix"), kind("incident"), kind("feature"), kind("note"), kind("chore")),
            (Some(2), Some(1), Some(1), Some(0), Some(1))
        );
        assert_eq!(s.kinds.last().unwrap().name, "chore", "unknown kinds go after the known ones");
        assert_eq!(
            s.authors,
            vec![
                Count { name: "ann".into(), count: 2 },
                Count { name: "bob".into(), count: 2 },
                Count { name: "".into(), count: 1 }
            ]
        );
        assert_eq!(s.agents, vec![Count { name: "claude-code".into(), count: 5 }]);
        assert_eq!(s.without_modules, 1);
        assert_eq!(s.entries, 5);
    }

    #[test]
    fn ranks_painful_modules() {
        let entries = [
            entry("2026-05-05T10:00:00Z", "fix", &["a/x"], None),
            entry("2026-05-06T10:00:00Z", "fix", &["a/y"], None),
            entry("2026-05-07T10:00:00Z", "incident", &["a/y"], None),
            entry("2026-05-08T10:00:00Z", "feature", &["a/x", "a/z"], None),
            entry("2026-05-09T10:00:00Z", "feature", &["a/x"], None),
            entry("2026-05-09T11:00:00Z", "fix", &["a/w"], None),
        ];
        let s = aggregate(&[module("a/y", &[])], &entries, t("2026-05-10T00:00:00Z"));
        let ids: Vec<_> = s.painful.iter().map(|m| m.id.as_str()).collect();
        // y: 2 pain; x: 1 pain, 3 total; w: 1 pain, 1 total; z has no pain.
        assert_eq!(ids, ["a/y", "a/x", "a/w"]);
        assert_eq!((s.painful[0].fixes, s.painful[0].incidents, s.painful[0].title.as_str()), (1, 1, "A/Y"));
        assert_eq!((s.painful[2].title.as_str(), s.painful[2].repo.as_deref()), ("w", Some("a")));
    }

    #[test]
    fn computes_degrees() {
        let modules = [module("a/x", &["a/common", "b/api"]), module("a/y", &["a/common"]), module("a/common", &[])];
        let s = aggregate(&modules, &[], t("2026-05-10T00:00:00Z"));
        let deg: Vec<_> = s.connected.iter().map(|d| (d.id.as_str(), d.uses, d.used_by)).collect();
        assert_eq!(deg, [("a/common", 0, 2), ("a/x", 2, 0), ("b/api", 0, 1), ("a/y", 1, 0)]);
    }
}
