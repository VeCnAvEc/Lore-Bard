//! Keeping the knowledge base fresh: `lore ingest`, `lore stale`, `lore refresh`, `lore impact`,
//! `lore dead`, `lore doctor`.

use crate::context;
use anyhow::{bail, Result};
use lorebard_core::ingest::{self, Options};
use lorebard_core::{deadcode, health, impact, refresh, stale, usage, Workspace};

pub fn ingest(
    project: Option<&str>,
    repo: Option<String>,
    since: Option<String>,
    limit: Option<usize>,
    dry_run: bool,
) -> Result<()> {
    let ws = context::open(project)?;
    let names: Vec<String> = match repo {
        Some(r) => vec![r],
        None => ws.manifest.repos.iter().filter(|r| ws.repo_path(&r.name).is_some()).map(|r| r.name.clone()).collect(),
    };
    if names.is_empty() {
        bail!("no repos linked on this machine — `lore repo path <name> <dir>`");
    }
    let opts = Options { since, limit };
    let mut total = 0;
    for name in names {
        let plan = ingest::plan(&ws, &name, &opts)?;
        let commits: usize = plan.groups.iter().map(|g| g.commits.len()).sum();
        println!(
            "{name}: {} — {commits} new commit(s), {} already logged, {} draft(s)",
            plan.range,
            plan.skipped,
            plan.groups.len()
        );
        for g in &plan.groups {
            let mods = if g.modules.is_empty() { "-".to_string() } else { g.modules.join(", ") };
            println!(
                "  [{}] {}  ({}, {})  modules: {mods}",
                g.kind(),
                g.title(),
                g.commits[0].author,
                g.commits[0].day
            );
            for c in &g.commits {
                println!("      {} {}", c.short, c.subject);
            }
        }
        if !dry_run {
            let written = ingest::apply(&ws, &plan)?;
            for e in &written {
                println!("  + {}", e.file);
            }
            total += written.len();
        }
    }
    if dry_run {
        println!("dry run: nothing written");
    } else {
        println!("created {total} draft entries; state in {} — commit it with `lore sync`", ingest::STATE_FILE);
    }
    Ok(())
}

pub fn stale_report(ws: &Workspace) -> Result<String> {
    let list = stale::stale_modules(ws, &ws.modules()?);
    if list.is_empty() {
        return Ok(
            "No stale modules: every doc is newer than the code it covers (repos not linked here are not checked).\n"
                .into(),
        );
    }
    let mut out = format!("{} stale module(s) — code changed after the doc was updated:\n", list.len());
    for s in &list {
        let c = &s.commits[0];
        out += &format!(
            "{:<32} {:>3} commit(s) since {}  newest: {} {} ({})\n",
            s.id,
            s.commits.len(),
            s.updated.format("%Y-%m-%d"),
            c.short,
            c.subject,
            c.committed.format("%Y-%m-%d")
        );
    }
    Ok(out)
}

pub fn stale_cmd(project: Option<&str>, json: bool) -> Result<()> {
    let ws = context::open(project)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&stale::stale_modules(&ws, &ws.modules()?))?);
    } else {
        print!("{}", stale_report(&ws)?);
    }
    Ok(())
}

pub fn impact_cmd(project: Option<&str>, opts: &impact::Options, json: bool) -> Result<()> {
    let ws = context::open(project)?;
    let report = impact::analyze(&ws, &std::env::current_dir()?, opts)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.render());
    }
    Ok(())
}

pub fn refresh_cmd(project: Option<&str>, module: Option<&str>, limit: usize) -> Result<()> {
    let ws = context::open(project)?;
    print!("{}", refresh::plan(&ws, module, limit)?.render(&ws.root)?);
    Ok(())
}

pub fn usage_cmd(project: Option<&str>, days: Option<u32>, home: Option<&std::path::Path>, json: bool) -> Result<()> {
    let ws = context::open(project)?;
    let now = chrono::Utc::now();
    let report = usage::report(&ws, &usage::claude_home(home)?, days, now)?;
    let commits = lorebard_core::coverage::commits(&ws, days, now)?;
    if json {
        let mut value = serde_json::to_value(&report)?;
        value["commit_coverage"] = serde_json::to_value(&commits)?;
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        print!("{}", usage::render(&report));
        match (commits.since, commits.total) {
            (Some(since), total) if total > 0 => println!(
                "- Коммиты с записью в логе: {} из {total} ({:.0}%), с {}.",
                commits.logged,
                commits.logged as f64 / total as f64 * 100.0,
                since.format("%Y-%m-%d")
            ),
            _ => println!("- Коммиты с записью в логе: нет данных (пустой лог или репы не привязаны)."),
        }
    }
    Ok(())
}

/// Prints the report; exits with 1 when there are errors.
pub fn doctor(project: Option<&str>, json: bool) -> Result<()> {
    let ws = context::open(project)?;
    let report = health::run(&ws)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.render(15));
    }
    if report.errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

pub fn dead_cmd(project: Option<&str>, module: Option<&str>, json: bool) -> Result<()> {
    let ws = context::open(project)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&dead_filtered(&ws, module)?)?);
    } else {
        print!("{}", dead_report(&ws, module)?);
    }
    Ok(())
}

fn dead_filtered(ws: &Workspace, module: Option<&str>) -> Result<deadcode::DeadReport> {
    let mut report = deadcode::analyze(ws)?;
    if let Some(m) = module {
        let inside = |id: &Option<String>| id.as_deref().is_some_and(|id| id == m || id.starts_with(&format!("{m}/")));
        report.files.retain(|f| inside(&f.module));
        report.exports.retain(|e| inside(&e.module));
        report.deps.retain(|d| inside(&d.module));
        report.endpoints.retain(|e| inside(&e.module));
    }
    Ok(report)
}

/// Unused files and exports as text, for `lore dead` and the `lore_dead` MCP tool.
pub fn dead_report(ws: &Workspace, module: Option<&str>) -> Result<String> {
    use std::fmt::Write;
    let report = dead_filtered(ws, module)?;
    let mut out = String::new();
    for r in &report.repos {
        match &r.skipped {
            Some(why) => writeln!(out, "{}: skipped — {why}", r.name)?,
            None => writeln!(out, "{}: {} files, {} entry points", r.name, r.files, r.entries)?,
        }
    }
    let lines: usize = report.files.iter().map(|f| f.lines).sum();
    writeln!(out, "\nUnreachable files: {} ({lines} lines)", report.files.len())?;
    for f in &report.files {
        let m = f.module.as_ref().map(|m| format!("  [{m}]")).unwrap_or_default();
        writeln!(out, "  {}/{}  ({} lines){m}", f.repo, f.path, f.lines)?;
    }
    writeln!(out, "\nUnused exports: {}", report.exports.len())?;
    for e in &report.exports {
        writeln!(out, "  {}/{}:{}  {} {}", e.repo, e.path, e.line, e.kind, e.name)?;
    }
    let outside = report.endpoints.iter().filter(|e| e.external.is_some()).count();
    writeln!(
        out,
        "\nUnused endpoints: {} ({outside} more may serve outside callers)",
        report.endpoints.len() - outside
    )?;
    for e in report.endpoints.iter().filter(|e| e.external.is_none()) {
        writeln!(out, "  {}/{}:{}  {} {}", e.repo, e.file, e.line, e.method, e.path)?;
    }
    writeln!(out, "\nUnused npm dependencies: {}", report.deps.len())?;
    for d in &report.deps {
        let kind = if d.dev { "dev" } else { "prod" };
        let dead = if d.only_dead { "  (only in unreachable files)" } else { "" };
        writeln!(out, "  {}/{}  {} {} [{kind}]{dead}", d.repo, d.path, d.name, d.version)?;
    }
    if !report.notes.is_empty() {
        writeln!(out, "\nLimits:")?;
        report.notes.iter().try_for_each(|n| writeln!(out, "  {n}"))?;
    }
    if !report.files.is_empty() || !report.exports.is_empty() || !report.endpoints.is_empty() {
        writeln!(
            out,
            "\nStatic analysis: code reached only by reflection, string-based DI or external callers looks unused too — check before deleting."
        )?;
    }
    Ok(out)
}
