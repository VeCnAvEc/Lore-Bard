//! Keeping the knowledge base fresh: `lore ingest`, `lore stale`, `lore doctor`.

use crate::context;
use anyhow::{bail, Result};
use lorebard_core::ingest::{self, Options};
use lorebard_core::{health, stale, Workspace};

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
