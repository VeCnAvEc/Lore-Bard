//! `lore doctor`: consistency and freshness checks over the knowledge base.

use crate::model::{Entry, Module, Risk};
use crate::{stale, Workspace};
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use walkdir::WalkDir;

/// Marker of the stub body written by `upsert_module`.
pub const PLACEHOLDER: &str = "_What this module is responsible for._";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub check: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub project: String,
    pub modules: usize,
    pub entries: usize,
    pub risks: usize,
    pub stale: usize,
    pub errors: usize,
    pub warnings: usize,
    pub issues: Vec<Issue>,
}

/// (check, severity, heading) in display order.
const CHECKS: &[(&str, Severity, &str)] = &[
    ("frontmatter", Severity::Error, "files with invalid frontmatter"),
    ("unknown-module", Severity::Error, "entries and risks referencing undocumented modules"),
    ("missing-dependency", Severity::Error, "depends_on targets that do not exist"),
    ("duplicate-risk", Severity::Error, "risks sharing an id"),
    ("duplicate-commit", Severity::Warning, "commits referenced by several entries"),
    ("no-description", Severity::Warning, "modules without a description"),
    ("no-modules", Severity::Warning, "entries without modules"),
    ("risk-no-modules", Severity::Warning, "risks without modules (never shown in a brief)"),
    ("stale", Severity::Warning, "stale modules (code changed after the doc)"),
    ("repo-path", Severity::Warning, "repos not linked on this machine"),
];

fn md_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .map(|e| e.into_path())
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()) == Some("md"))
        .collect();
    v.sort();
    v
}

/// True if the body has no prose besides headings and the stub placeholder.
pub fn is_undescribed(m: &Module) -> bool {
    m.body.contains(PLACEHOLDER)
        || (m.meta.summary.trim().is_empty()
            && m.body.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')))
}

pub fn run(ws: &Workspace) -> Result<Report> {
    let mut issues = Vec::new();
    let mut push = |check: &'static str, message: String, file: Option<String>| {
        let severity = CHECKS.iter().find(|c| c.0 == check).unwrap().1;
        issues.push(Issue { severity, check, message, file });
    };

    let rel = |p: &Path| crate::util::rel_slash(p, &ws.root);
    let mut modules: Vec<Module> = Vec::new();
    for p in md_files(&ws.root.join("modules")) {
        match ws.load_module(&p) {
            Ok(m) => modules.push(m),
            Err(e) => push("frontmatter", format!("{e:#}"), Some(rel(&p))),
        }
    }
    let mut entries: Vec<Entry> = Vec::new();
    for p in md_files(&ws.root.join("log")) {
        match ws.load_entry(&p) {
            Ok(e) => entries.push(e),
            Err(e) => push("frontmatter", format!("{e:#}"), Some(rel(&p))),
        }
    }
    entries.sort_by_key(|e| e.meta.date);
    let mut risks: Vec<Risk> = Vec::new();
    for p in ws.risk_files() {
        match ws.load_risk(&p) {
            Ok(r) => risks.push(r),
            Err(e) => push("frontmatter", format!("{e:#}"), Some(rel(&p))),
        }
    }

    let known: BTreeSet<&str> = modules.iter().map(|m| m.meta.id.as_str()).collect();
    let mut risk_ids: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for r in &risks {
        risk_ids.entry(&r.meta.id).or_default().push(&r.file);
        let unknown: Vec<&str> = r.meta.modules.iter().map(String::as_str).filter(|m| !known.contains(m)).collect();
        if !unknown.is_empty() {
            push("unknown-module", unknown.join(", "), Some(r.file.clone()));
        }
        if r.meta.modules.is_empty() {
            push("risk-no-modules", r.meta.title.clone(), Some(r.file.clone()));
        }
    }
    for (id, files) in risk_ids.iter().filter(|(_, files)| files.len() > 1) {
        push("duplicate-risk", format!("{id}: {}", files.join(", ")), None);
    }
    for e in &entries {
        let unknown: Vec<&str> = e.meta.modules.iter().map(String::as_str).filter(|m| !known.contains(m)).collect();
        if !unknown.is_empty() {
            push("unknown-module", unknown.join(", "), Some(e.file.clone()));
        }
        if e.meta.modules.is_empty() {
            push("no-modules", e.meta.title.clone(), Some(e.file.clone()));
        }
    }
    for m in &modules {
        let missing: Vec<&str> = m.meta.depends_on.iter().map(String::as_str).filter(|d| !known.contains(d)).collect();
        if !missing.is_empty() {
            push("missing-dependency", format!("{} → {}", m.meta.id, missing.join(", ")), Some(m.file.clone()));
        }
        if is_undescribed(m) {
            push("no-description", m.meta.id.clone(), Some(m.file.clone()));
        }
    }

    // Abbreviated shas: compare on the first 7 characters.
    let mut by_sha: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        let shas: BTreeSet<String> = e
            .meta
            .commits
            .iter()
            .map(|c| c.trim().to_lowercase())
            .filter(|c| c.len() >= 7)
            .map(|c| c[..7].to_string())
            .collect();
        for sha in shas {
            by_sha.entry(sha).or_default().push(&e.meta.id);
        }
    }
    for (sha, ids) in by_sha.iter().filter(|(_, ids)| ids.len() > 1) {
        push("duplicate-commit", format!("{sha}: {}", ids.join(", ")), None);
    }

    let stale = stale::stale_modules(ws, &modules);
    for s in &stale {
        let newest = &s.commits[0];
        push(
            "stale",
            format!(
                "{} — {} commit(s) since {}, newest {} {}",
                s.id,
                s.commits.len(),
                s.updated.format("%Y-%m-%d"),
                newest.short,
                newest.subject
            ),
            None,
        );
    }

    for r in &ws.manifest.repos {
        match ws.repo_path(&r.name) {
            None => push("repo-path", format!("{} — `lore repo path {} <dir>`", r.name, r.name), None),
            Some(p) if !p.is_dir() => push("repo-path", format!("{} — {} does not exist", r.name, p.display()), None),
            _ => {}
        }
    }

    let errors = issues.iter().filter(|i| i.severity == Severity::Error).count();
    Ok(Report {
        project: ws.name().to_string(),
        modules: modules.len(),
        entries: entries.len(),
        risks: risks.len(),
        stale: stale.len(),
        errors,
        warnings: issues.len() - errors,
        issues,
    })
}

impl Report {
    /// Human-readable report grouped by check; at most `per_check` items per group.
    pub fn render(&self, per_check: usize) -> String {
        let mut out = format!(
            "lore doctor — {}: {} modules, {} entries, {} risks\n\n",
            self.project, self.modules, self.entries, self.risks
        );
        for (check, severity, heading) in CHECKS {
            let items: Vec<&Issue> = self.issues.iter().filter(|i| i.check == *check).collect();
            let label = match (items.is_empty(), severity) {
                (true, _) => "ok   ",
                (false, Severity::Error) => "ERROR",
                (false, Severity::Warning) => "warn ",
            };
            // Groups with items are set off by blank lines.
            if !items.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out += &format!("{label} {heading}: {}\n", items.len());
            for i in items.iter().take(per_check) {
                match &i.file {
                    Some(f) => out += &format!("      {f}: {}\n", i.message),
                    None => out += &format!("      {}\n", i.message),
                }
            }
            if items.len() > per_check {
                out += &format!("      … and {} more (--json for all)\n", items.len() - per_check);
            }
            if !items.is_empty() {
                out.push('\n');
            }
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        out += &format!("{} error(s), {} warning(s)\n", self.errors, self.warnings);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::tests::{commit, fixture};
    use crate::model::{ModulePatch, NewEntry};

    #[test]
    fn reports_broken_risks() {
        let (ws, _mono) = fixture("health-risks");
        let risk = |id: &str, severity: &str, modules: &str| {
            format!("---\nid: {id}\ntitle: t\nseverity: {severity}\nstatus: open\nmodules: {modules}\nfound: 2026-11-02\n---\n")
        };
        let dir = ws.root.join("risks");
        std::fs::create_dir_all(&dir).unwrap();
        // The format's README is not a risk, even though it quotes frontmatter.
        std::fs::write(dir.join("README.md"), "# Риски\n\n```markdown\n---\nid: x\n---\n```\n").unwrap();
        std::fs::write(dir.join("ok.md"), risk("ok", "high", "[back/billing]")).unwrap();
        assert_eq!(run(&ws).unwrap().errors, 0, "{:#?}", run(&ws).unwrap().issues);

        std::fs::write(dir.join("ghost.md"), risk("ghost", "high", "[back/ghost]")).unwrap();
        std::fs::write(dir.join("bad-severity.md"), risk("bad", "urgent", "[back/billing]")).unwrap();
        std::fs::write(dir.join("no-frontmatter.md"), "just text\n").unwrap();
        std::fs::write(dir.join("copy.md"), risk("ok", "low", "[back/billing]")).unwrap();
        std::fs::write(dir.join("orphan.md"), risk("orphan", "low", "[]")).unwrap();

        let r = run(&ws).unwrap();
        let count = |c: &str| r.issues.iter().filter(|i| i.check == c).count();
        assert_eq!(count("frontmatter"), 2, "{:#?}", r.issues);
        assert_eq!(count("unknown-module"), 1);
        assert_eq!(count("duplicate-risk"), 1);
        assert_eq!(count("risk-no-modules"), 1);
        assert_eq!(r.errors, 4);
        assert_eq!(r.risks, 4);
        assert!(r.issues.iter().any(|i| i.file.as_deref() == Some("risks/ghost.md")));
    }

    #[test]
    fn reports_problems() {
        let (ws, mono) = fixture("health");
        ws.upsert_module(ModulePatch {
            id: "back/api".into(),
            summary: Some("HTTP API".into()),
            depends_on: Some(vec!["back/billing".into(), "back/ghost".into()]),
            body: Some("# api\n\nServes requests.\n".into()),
            ..Default::default()
        })
        .unwrap();
        ws.add_entry(NewEntry {
            title: "a".into(),
            modules: vec!["back/nope".into()],
            commits: vec!["abcdef1".into()],
            ..Default::default()
        })
        .unwrap();
        ws.add_entry(NewEntry { title: "b".into(), commits: vec!["abcdef12".into()], ..Default::default() }).unwrap();
        std::fs::write(ws.root.join("log/broken.md"), "---\nid: [\n---\nx").unwrap();
        // Backdate the billing doc, then change its code.
        let f = ws.module_file("back/billing");
        let text = std::fs::read_to_string(&f).unwrap();
        let text: String = text.lines().filter(|l| !l.starts_with("updated:")).map(|l| format!("{l}\n")).collect();
        std::fs::write(&f, text.replace("paths:", "updated: 2026-01-02\npaths:")).unwrap();
        commit(&mono, "back/src/modules/billing/a.ts", "fix: billing bug", "ann", "2026-02-01T10:00:00+00:00");

        let r = run(&ws).unwrap();
        let count = |c: &str| r.issues.iter().filter(|i| i.check == c).count();
        assert_eq!(count("frontmatter"), 1);
        assert_eq!(count("unknown-module"), 1);
        assert_eq!(count("missing-dependency"), 1);
        assert_eq!(count("duplicate-commit"), 1);
        assert_eq!(count("no-description"), 1, "{:#?}", r.issues);
        assert_eq!(count("no-modules"), 1);
        assert_eq!(r.stale, 1);
        assert_eq!(r.errors, 3);
        assert!(r.render(5).contains("back/billing — 1 commit(s) since 2026-01-02"));

        let info = stale::check(&ws, &ws.modules().unwrap());
        assert_eq!(info["back/billing"].commits[0].subject, "fix: billing bug");
        assert!(!info.contains_key("back/api"), "no paths -> not checked");
    }
}
