//! One week of the log, summed up for a human: entries by module and kind, decisions and incidents
//! in full, risks opened and closed, modules that appear in the log for the first time.
//!
//! Plain aggregation of what the context repo already holds. A risk has no closing date of its own,
//! so that comes from the git history of its file (the commit that set the closed status), or from
//! the file's modification time while the change is not committed yet.

use crate::gitlog::git;
use crate::model::{Entry, Module, Risk};
use crate::stats::{week_start, Count};
use crate::Workspace;
use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

const MONTHS: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];

#[derive(Debug, Clone, Serialize)]
pub struct EntryRef {
    pub id: String,
    pub date: DateTime<Utc>,
    pub kind: String,
    pub title: String,
}

#[derive(Debug, Serialize)]
pub struct ModuleDigest {
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    /// The module has no entry before this week.
    pub first_time: bool,
    pub kinds: BTreeMap<String, usize>,
    /// Oldest first.
    pub entries: Vec<EntryRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RiskRef {
    pub id: String,
    pub title: String,
    pub severity: String,
    pub status: String,
    pub modules: Vec<String>,
    /// `found` for an opened risk; for a closed one, when its status changed.
    pub date: NaiveDate,
    /// The closing date is the file's modification time: the change is not in git yet.
    pub approximate: bool,
}

#[derive(Debug, Serialize)]
pub struct WeekOption {
    pub week: NaiveDate,
    pub entries: usize,
}

#[derive(Debug, Serialize)]
pub struct Digest {
    pub project: String,
    /// Monday (UTC) of the week.
    pub week: NaiveDate,
    /// Its Sunday.
    pub end: NaiveDate,
    /// Weeks that have entries, newest first, for choosing another one.
    pub weeks: Vec<WeekOption>,
    pub total: usize,
    /// Kinds present this week, in the canonical order.
    pub kinds: Vec<Count>,
    /// Most active first.
    pub modules: Vec<ModuleDigest>,
    pub without_modules: Vec<EntryRef>,
    /// In full, oldest first.
    pub decisions: Vec<Entry>,
    pub incidents: Vec<Entry>,
    pub risks_opened: Vec<RiskRef>,
    pub risks_closed: Vec<RiskRef>,
    /// The same digest as Markdown.
    pub markdown: String,
}

/// When each closed risk got its status: (moment, is it only the file's modification time).
pub type Closures = HashMap<String, (DateTime<Utc>, bool)>;

/// The digest of the week containing `day`; without one, of the latest week that has entries.
pub fn build(ws: &Workspace, day: Option<NaiveDate>) -> Result<Digest> {
    let risks = ws.risks()?;
    let closures = risk_closures(ws, &risks);
    Ok(compose(ws.name(), &ws.modules()?, &ws.entries()?, &risks, &closures, day, Utc::now()))
}

/// Reads the closing moments from the context repo's history: the newest commit that wrote the
/// risk's current status into its file.
pub fn risk_closures(ws: &Workspace, risks: &[Risk]) -> Closures {
    let closed: Vec<&Risk> = risks.iter().filter(|r| !r.is_open()).collect();
    let mut out = Closures::new();
    if closed.is_empty() {
        return out;
    }
    // Newest first, so the first `+status:` seen for a file is its latest change.
    let log = git(&ws.root, &["log", "--format=%x1e%cI", "-p", "-U0", "--", "risks"]).unwrap_or_default();
    let mut latest: HashMap<String, (DateTime<Utc>, String)> = HashMap::new();
    for rec in log.split('\u{1e}') {
        let mut lines = rec.lines();
        let Some(at) = lines.next().and_then(|d| DateTime::parse_from_rfc3339(d.trim()).ok()) else { continue };
        let mut file = "";
        for line in lines {
            if let Some(path) = line.strip_prefix("+++ b/") {
                file = path.trim();
            } else if let Some(status) = line.strip_prefix("+status:") {
                latest.entry(file.to_string()).or_insert((at.with_timezone(&Utc), status.trim().to_string()));
            }
        }
    }
    for r in closed {
        // The context may be a subdirectory of its git repository.
        let committed = latest
            .iter()
            .find(|(path, (_, status))| path.ends_with(r.file.as_str()) && status == r.meta.status.as_str())
            .map(|(_, (at, _))| (*at, false));
        let touched = || {
            let modified = std::fs::metadata(ws.root.join(&r.file)).and_then(|m| m.modified()).ok()?;
            Some((DateTime::<Utc>::from(modified), true))
        };
        if let Some(when) = committed.or_else(touched) {
            out.insert(r.meta.id.clone(), when);
        }
    }
    out
}

fn entry_ref(e: &Entry) -> EntryRef {
    EntryRef { id: e.meta.id.clone(), date: e.meta.date, kind: e.meta.kind.clone(), title: e.meta.title.clone() }
}

fn risk_ref(r: &Risk, date: NaiveDate, approximate: bool) -> RiskRef {
    RiskRef {
        id: r.meta.id.clone(),
        title: r.meta.title.clone(),
        severity: r.meta.severity.as_str().into(),
        status: r.meta.status.as_str().into(),
        modules: r.meta.modules.clone(),
        date,
        approximate,
    }
}

pub fn compose(
    project: &str,
    modules: &[Module],
    entries: &[Entry],
    risks: &[Risk],
    closures: &Closures,
    day: Option<NaiveDate>,
    now: DateTime<Utc>,
) -> Digest {
    let mut per_week: BTreeMap<NaiveDate, usize> = BTreeMap::new();
    for e in entries {
        *per_week.entry(week_start(e.meta.date)).or_default() += 1;
    }
    let monday = |d: NaiveDate| d - Duration::days(d.weekday().num_days_from_monday() as i64);
    let week = day.map(monday).or_else(|| per_week.keys().next_back().copied()).unwrap_or_else(|| week_start(now));
    let end = week + Duration::days(6);
    let inside = |d: NaiveDate| d >= week && d <= end;

    // Oldest first: a week reads as a story.
    let mut this: Vec<&Entry> = entries.iter().filter(|e| week_start(e.meta.date) == week).collect();
    this.sort_by(|a, b| a.meta.date.cmp(&b.meta.date).then_with(|| a.meta.id.cmp(&b.meta.id)));

    let mut seen_before: HashMap<&str, bool> = HashMap::new();
    for e in entries.iter().filter(|e| week_start(e.meta.date) < week) {
        for m in &e.meta.modules {
            seen_before.insert(m, true);
        }
    }
    let docs: HashMap<&str, &Module> = modules.iter().map(|m| (m.meta.id.as_str(), m)).collect();
    let mut by_module: BTreeMap<&str, ModuleDigest> = BTreeMap::new();
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    let mut without_modules = Vec::new();
    for e in &this {
        *kinds.entry(e.meta.kind.as_str()).or_default() += 1;
        if e.meta.modules.is_empty() {
            without_modules.push(entry_ref(e));
        }
        for id in &e.meta.modules {
            let m = by_module.entry(id).or_insert_with(|| ModuleDigest {
                id: id.clone(),
                title: docs
                    .get(id.as_str())
                    .map(|m| m.meta.title.clone())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_default(),
                repo: docs
                    .get(id.as_str())
                    .and_then(|m| m.meta.repo.clone())
                    .or_else(|| id.split_once('/').map(|(r, _)| r.to_string())),
                first_time: !seen_before.contains_key(id.as_str()),
                kinds: BTreeMap::new(),
                entries: Vec::new(),
            });
            *m.kinds.entry(e.meta.kind.clone()).or_default() += 1;
            m.entries.push(entry_ref(e));
        }
    }
    let mut module_list: Vec<ModuleDigest> = by_module.into_values().collect();
    module_list.sort_by(|a, b| b.entries.len().cmp(&a.entries.len()).then_with(|| a.id.cmp(&b.id)));

    let mut kind_list: Vec<Count> = crate::model::ENTRY_KINDS
        .iter()
        .filter_map(|k| kinds.remove(k).map(|count| Count { name: k.to_string(), count }))
        .collect();
    kind_list.extend(kinds.into_iter().map(|(k, count)| Count { name: k.to_string(), count }));

    let full = |kind: &str| this.iter().filter(|e| e.meta.kind == kind).map(|e| (*e).clone()).collect::<Vec<Entry>>();
    let mut risks_opened: Vec<RiskRef> =
        risks.iter().filter(|r| inside(r.meta.found)).map(|r| risk_ref(r, r.meta.found, false)).collect();
    let mut risks_closed: Vec<RiskRef> = risks
        .iter()
        .filter(|r| !r.is_open())
        .filter_map(|r| closures.get(&r.meta.id).map(|(at, approx)| risk_ref(r, at.date_naive(), *approx)))
        .filter(|r| inside(r.date))
        .collect();
    let by_severity = |a: &RiskRef, b: &RiskRef| {
        let rank = |r: &RiskRef| crate::model::RISK_SEVERITIES.iter().position(|s| *s == r.severity);
        rank(a).cmp(&rank(b)).then_with(|| a.id.cmp(&b.id))
    };
    risks_opened.sort_by(by_severity);
    risks_closed.sort_by(by_severity);

    let mut out = Digest {
        project: project.to_string(),
        week,
        end,
        weeks: per_week.into_iter().rev().map(|(week, entries)| WeekOption { week, entries }).collect(),
        total: this.len(),
        kinds: kind_list,
        modules: module_list,
        without_modules,
        decisions: full("decision"),
        incidents: full("incident"),
        risks_opened,
        risks_closed,
        markdown: String::new(),
    };
    out.markdown = markdown(&out);
    out
}

fn day_month(d: NaiveDate) -> String {
    format!("{} {}", d.day(), MONTHS[d.month0() as usize])
}

/// `3–9 ноября 2026`, `27 октября – 2 ноября 2026`, `29 декабря 2025 – 4 января 2026`.
pub fn span(from: NaiveDate, to: NaiveDate) -> String {
    if from.year() != to.year() {
        format!("{} {} – {} {}", day_month(from), from.year(), day_month(to), to.year())
    } else if from.month() != to.month() {
        format!("{} – {} {}", day_month(from), day_month(to), to.year())
    } else {
        format!("{}–{} {}", from.day(), day_month(to), to.year())
    }
}

/// An entry body under a deeper heading: its own `# title` goes, the other headings sink by `by`.
fn demote(body: &str, by: usize) -> String {
    let mut out = String::new();
    let (mut fenced, mut started) = (false, false);
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let heading = !fenced && line.starts_with('#');
        if heading && !started && line.starts_with("# ") {
            started = true;
            continue;
        }
        started |= !line.trim().is_empty();
        if heading {
            out.push_str(&"#".repeat(by));
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn kinds_line<'a>(kinds: impl Iterator<Item = (&'a str, usize)>) -> String {
    kinds.map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", ")
}

fn markdown(d: &Digest) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}: неделя {}\n", d.project, span(d.week, d.end));
    if d.total == 0 && d.risks_opened.is_empty() && d.risks_closed.is_empty() {
        out.push_str("За эту неделю записей в логе нет.\n");
        return out;
    }
    let _ = writeln!(
        out,
        "Записей: {} ({}) · модулей: {} · рисков открыто: {}, закрыто: {}\n",
        d.total,
        kinds_line(d.kinds.iter().map(|c| (c.name.as_str(), c.count))),
        d.modules.len(),
        d.risks_opened.len(),
        d.risks_closed.len()
    );
    for (title, list) in [("Решения", &d.decisions), ("Инциденты", &d.incidents)] {
        if list.is_empty() {
            continue;
        }
        let _ = writeln!(out, "## {title}\n");
        for e in list {
            let _ = writeln!(out, "### {}\n", e.meta.title);
            let mut facts = vec![day_month(e.meta.date.date_naive())];
            facts.extend(e.meta.modules.iter().map(|m| format!("`{m}`")));
            let _ = writeln!(out, "{}\n", facts.join(" · "));
            let body = demote(&e.body, 2);
            if !body.is_empty() {
                let _ = writeln!(out, "{body}\n");
            }
        }
    }
    if !d.risks_opened.is_empty() || !d.risks_closed.is_empty() {
        out.push_str("## Риски\n\n");
        for (title, list, closed) in [("Открыты", &d.risks_opened, false), ("Закрыты", &d.risks_closed, true)]
        {
            if list.is_empty() {
                continue;
            }
            let _ = writeln!(out, "**{title}: {}**\n", list.len());
            for r in list {
                let modules = r.modules.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                let tail = if modules.is_empty() { String::new() } else { format!(" — {modules}") };
                let how = if closed { format!(", {}", r.status) } else { String::new() };
                let _ = writeln!(out, "- **{}** {} (`{}`{how}){tail}", r.severity, r.title, r.id);
            }
            out.push('\n');
        }
    }
    let fresh: Vec<&ModuleDigest> = d.modules.iter().filter(|m| m.first_time).collect();
    if !fresh.is_empty() {
        out.push_str("## Модули, затронутые впервые\n\n");
        for m in fresh {
            let title = if m.title.is_empty() { String::new() } else { format!(" — {}", m.title) };
            let _ = writeln!(out, "- `{}`{title}", m.id);
        }
        out.push('\n');
    }
    if !d.modules.is_empty() {
        out.push_str("## По модулям\n\n");
        for m in &d.modules {
            let title = if m.title.is_empty() { String::new() } else { format!(" — {}", m.title) };
            let kinds = kinds_line(m.kinds.iter().map(|(k, n)| (k.as_str(), *n)));
            let _ = writeln!(out, "### `{}`{title} ({kinds})\n", m.id);
            for e in &m.entries {
                let _ = writeln!(out, "- {}: {} ({})", e.kind, e.title, day_month(e.date.date_naive()));
            }
            out.push('\n');
        }
    }
    if !d.without_modules.is_empty() {
        out.push_str("## Без модулей\n\n");
        for e in &d.without_modules {
            let _ = writeln!(out, "- {}: {} ({})", e.kind, e.title, day_month(e.date.date_naive()));
        }
        out.push('\n');
    }
    out.trim_end().to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::tests::{sh, tmp};
    use crate::model::{EntryMeta, ModuleMeta, NewRisk, RiskMeta, RiskSeverity, RiskStatus};

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn entry(date: &str, kind: &str, title: &str, modules: &[&str], body: &str) -> Entry {
        Entry {
            meta: EntryMeta {
                id: format!("{}-{title}", &date[..10]),
                date: t(date),
                kind: kind.into(),
                title: title.into(),
                modules: modules.iter().map(|m| m.to_string()).collect(),
                agent: None,
                author: None,
                commits: vec![],
                tags: vec![],
            },
            body: body.into(),
            file: String::new(),
        }
    }

    fn module(id: &str, title: &str) -> Module {
        Module {
            meta: ModuleMeta { id: id.into(), title: title.into(), repo: Some("back".into()), ..Default::default() },
            body: String::new(),
            file: String::new(),
        }
    }

    fn risk(id: &str, severity: RiskSeverity, status: RiskStatus, found: &str) -> Risk {
        Risk {
            meta: RiskMeta {
                id: id.into(),
                title: format!("risk {id}"),
                severity,
                status,
                modules: vec!["back/fee".into()],
                files: vec![],
                found: d(found),
            },
            body: String::new(),
            file: format!("risks/{id}.md"),
            locations: vec![],
        }
    }

    fn sample() -> Digest {
        // 2026-11-02 is a Monday.
        let entries = [
            entry("2026-10-20T10:00:00Z", "fix", "old", &["back/fee"], ""),
            entry("2026-11-04T10:00:00Z", "fix", "b", &["back/fee", "back/auth"], ""),
            entry("2026-11-02T00:00:00Z", "feature", "a", &["back/fee"], ""),
            entry(
                "2026-11-05T10:00:00Z",
                "decision",
                "use zod",
                &["back/auth"],
                "# use zod\n\n## Reason\n\nless code\n\n```\n# not a heading\n```\n",
            ),
            entry("2026-11-08T23:59:59Z", "incident", "outage", &[], "## Notes\n\nfive minutes"),
            entry("2026-11-06T10:00:00Z", "chore", "tidy", &["front/ui"], ""),
            entry("2026-11-09T00:00:00Z", "fix", "next week", &["back/fee"], ""),
        ];
        let risks = [
            risk("low-new", RiskSeverity::Low, RiskStatus::Open, "2026-11-03"),
            risk("crit-new", RiskSeverity::Critical, RiskStatus::Fixed, "2026-11-08"),
            risk("closed-now", RiskSeverity::High, RiskStatus::Wontfix, "2026-09-01"),
            risk("closed-earlier", RiskSeverity::High, RiskStatus::Fixed, "2026-09-01"),
            risk("old-open", RiskSeverity::High, RiskStatus::Open, "2026-09-01"),
        ];
        let closures: Closures = [
            ("crit-new".to_string(), (t("2026-11-20T10:00:00Z"), false)),
            ("closed-now".to_string(), (t("2026-11-07T10:00:00Z"), true)),
            ("closed-earlier".to_string(), (t("2026-10-07T10:00:00Z"), false)),
        ]
        .into();
        let modules = [module("back/fee", "Fees"), module("back/auth", "Auth")];
        compose("demo", &modules, &entries, &risks, &closures, Some(d("2026-11-05")), t("2026-11-12T00:00:00Z"))
    }

    #[test]
    fn groups_the_week_by_module_and_kind() {
        let g = sample();
        assert_eq!((g.week, g.end, g.total), (d("2026-11-02"), d("2026-11-08"), 5));
        let kinds: Vec<(&str, usize)> = g.kinds.iter().map(|c| (c.name.as_str(), c.count)).collect();
        assert_eq!(kinds, [("fix", 1), ("feature", 1), ("decision", 1), ("incident", 1), ("chore", 1)]);
        let mods: Vec<(&str, usize, bool)> =
            g.modules.iter().map(|m| (m.id.as_str(), m.entries.len(), m.first_time)).collect();
        // `back/fee` had an entry in October; the other two appear for the first time.
        assert_eq!(mods, [("back/auth", 2, true), ("back/fee", 2, false), ("front/ui", 1, true)]);
        let titles: Vec<&str> = g.modules[1].entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["a", "b"], "oldest first");
        assert_eq!(g.modules[1].kinds, BTreeMap::from([("feature".to_string(), 1), ("fix".to_string(), 1)]));
        assert_eq!((g.modules[2].title.as_str(), g.modules[2].repo.as_deref()), ("", Some("front")));
        assert_eq!(g.without_modules.len(), 1);
        assert_eq!((g.decisions.len(), g.incidents.len()), (1, 1));
        let weeks: Vec<(NaiveDate, usize)> = g.weeks.iter().map(|w| (w.week, w.entries)).collect();
        assert_eq!(weeks, [(d("2026-11-09"), 1), (d("2026-11-02"), 5), (d("2026-10-19"), 1)]);
    }

    #[test]
    fn risks_open_by_found_date_and_close_by_their_closing_date() {
        let g = sample();
        let ids = |l: &[RiskRef]| l.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        // Found this week counts as opened even when it is closed by now.
        assert_eq!(ids(&g.risks_opened), ["crit-new", "low-new"]);
        assert_eq!(ids(&g.risks_closed), ["closed-now"]);
        assert!(g.risks_closed[0].approximate);
    }

    #[test]
    fn markdown_lists_decisions_in_full_under_their_own_headings() {
        let md = sample().markdown;
        assert!(md.starts_with("# demo: неделя 2–8 ноября 2026\n"), "{md}");
        assert!(md.contains("Записей: 5 (fix 1, feature 1, decision 1, incident 1, chore 1) · модулей: 3 · рисков открыто: 2, закрыто: 1"));
        assert!(md.contains("## Решения\n\n### use zod\n\n5 ноября · `back/auth`\n\n#### Reason\n\nless code\n\n```\n# not a heading\n```\n"));
        assert!(md.contains("## Инциденты\n\n### outage\n\n8 ноября\n\n#### Notes\n\nfive minutes\n"));
        assert!(md.contains("**Открыты: 2**\n\n- **critical** risk crit-new (`crit-new`) — `back/fee`\n"));
        assert!(md.contains("**Закрыты: 1**\n\n- **high** risk closed-now (`closed-now`, wontfix) — `back/fee`\n"));
        assert!(md.contains("## Модули, затронутые впервые\n\n- `back/auth` — Auth\n- `front/ui`\n"));
        assert!(
            md.contains("### `back/fee` — Fees (feature 1, fix 1)\n\n- feature: a (2 ноября)\n- fix: b (4 ноября)\n")
        );
        assert!(md.contains("## Без модулей\n\n- incident: outage (8 ноября)\n"));
    }

    #[test]
    fn defaults_to_the_latest_week_with_entries_and_survives_an_empty_log() {
        let entries = [entry("2026-10-20T10:00:00Z", "fix", "old", &[], "")];
        let now = t("2026-11-12T00:00:00Z");
        let g = compose("demo", &[], &entries, &[], &Closures::new(), None, now);
        assert_eq!((g.week, g.total), (d("2026-10-19"), 1));
        let empty = compose("demo", &[], &[], &[], &Closures::new(), None, now);
        assert_eq!((empty.week, empty.total), (d("2026-11-09"), 0));
        assert!(empty.markdown.contains("записей в логе нет"));
        assert_eq!(span(d("2026-10-26"), d("2026-11-01")), "26 октября – 1 ноября 2026");
        assert_eq!(span(d("2025-12-29"), d("2026-01-04")), "29 декабря 2025 – 4 января 2026");
    }

    #[test]
    fn closing_dates_come_from_git_then_from_the_file_time() {
        let root = tmp("digest");
        let ws = Workspace::init(&root.join("ctx"), "demo", "").unwrap();
        ws.upsert_module(crate::model::ModulePatch { id: "back/fee".into(), ..Default::default() }).unwrap();
        let add = |id: &str| {
            ws.add_risk(NewRisk {
                id: Some(id.into()),
                title: id.into(),
                severity: RiskSeverity::High,
                modules: vec!["back/fee".into()],
                files: vec![],
                problem: "p".into(),
                symptoms: "s".into(),
                fix: "f".into(),
                found: Some(d("2026-01-01")),
                body: None,
            })
            .unwrap();
        };
        let commit = |date: &str| {
            sh(&ws.root, &["add", "-A"]);
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-q", "-m", "x"])
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date)
                .current_dir(&ws.root)
                .status()
                .unwrap()
                .success();
            assert!(ok);
        };
        sh(&ws.root, &["init", "-q"]);
        for id in ["committed", "pending", "open"] {
            add(id);
        }
        commit("2026-02-01T10:00:00+00:00");
        ws.set_risk_status("committed", RiskStatus::Fixed).unwrap();
        commit("2026-03-05T10:00:00+00:00");
        // Closed in the working tree only.
        ws.set_risk_status("pending", RiskStatus::Wontfix).unwrap();

        let closures = risk_closures(&ws, &ws.risks().unwrap());
        assert_eq!(closures.get("committed"), Some(&(t("2026-03-05T10:00:00Z"), false)));
        let (at, approximate) = closures["pending"];
        assert!(approximate && at > t("2026-03-05T10:00:00Z"));
        assert!(!closures.contains_key("open"));
    }
}
