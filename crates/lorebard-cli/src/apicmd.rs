//! `lore api`: HTTP links between repos, unused endpoints and calls that hit no route.

use crate::context;
use anyhow::Result;
use lorebard_core::apilinks::{self, ApiReport};
use lorebard_core::model::ModulePatch;
use lorebard_core::Workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Debug, Default, Clone, Copy)]
pub struct View {
    pub unused: bool,
    pub unmatched: bool,
}

pub fn run(project: Option<&str>, view: View, json: bool, module: Option<&str>, write: bool) -> Result<()> {
    let ws = context::open(project)?;
    if write {
        return write_links(&ws);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&filtered(&ws, module)?)?);
    } else {
        print!("{}", report(&ws, view, module)?);
    }
    Ok(())
}

fn filtered(ws: &Workspace, module: Option<&str>) -> Result<ApiReport> {
    let mut r = apilinks::analyze(ws)?;
    if let Some(m) = module {
        let inside = |id: &Option<String>| id.as_deref().is_some_and(|id| id == m || id.starts_with(&format!("{m}/")));
        r.links.retain(|l| inside(&l.client_module) || inside(&l.server_module));
        r.unused.retain(|u| inside(&u.module));
        r.unmatched.retain(|u| inside(&u.module));
    }
    Ok(r)
}

/// The report as text, for `lore api` and the `lore_api` MCP tool.
pub fn report(ws: &Workspace, view: View, module: Option<&str>) -> Result<String> {
    let r = filtered(ws, module)?;
    let all = !view.unused && !view.unmatched;
    let mut out = String::new();
    for repo in &r.repos {
        match &repo.skipped {
            Some(why) => writeln!(out, "{}: skipped — {why}", repo.name)?,
            None => writeln!(out, "{}: {} routes, {} client calls", repo.name, repo.routes, repo.calls)?,
        }
    }
    let own = r.calls - r.external_calls;
    let percent = (r.matched * 100).checked_div(own).unwrap_or(0);
    writeln!(
        out,
        "{} of {own} calls to our APIs matched a route ({percent}%), {} external calls left out",
        r.matched, r.external_calls
    )?;

    if all {
        let mut groups: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for l in &r.links {
            let client = l.client_module.clone().unwrap_or_else(|| format!("{}/(no module)", l.client_repo));
            let server = l.server_module.clone().unwrap_or_else(|| format!("{}/(no module)", l.server_repo));
            let line = format!("{} {}  ({}:{})", l.method, l.path, l.file, l.line);
            groups.entry((client, server)).or_default().insert(line);
        }
        writeln!(out, "\nLinks: {} module pair(s)", groups.len())?;
        for ((client, server), lines) in &groups {
            writeln!(out, "  {client} → {server}  ({})", lines.len())?;
            for l in lines {
                writeln!(out, "    {l}")?;
            }
        }
    }
    if all || view.unused {
        let (open, outside): (Vec<_>, Vec<_>) = r.unused.iter().partition(|u| u.external.is_none());
        writeln!(out, "\nUnused endpoints: {} ({} more may serve outside callers)", open.len(), outside.len())?;
        if let Some(note) = &r.unused_note {
            writeln!(out, "  {note}")?;
        }
        for u in open.iter().chain(&outside) {
            let tag = u.external.as_ref().map(|e| format!("  [{e}]")).unwrap_or_default();
            writeln!(out, "  {} {}  {}/{}:{}{tag}", u.method, u.path, u.repo, u.file, u.line)?;
        }
    }
    if all || view.unmatched {
        writeln!(out, "\nUnmatched client calls: {}", r.unmatched.len())?;
        for u in &r.unmatched {
            let why = match u.reason.as_str() {
                "method" => format!("  [path exists with {}]", u.allowed.join(", ")),
                "dynamic" => "  [URL not known statically]".to_string(),
                _ => String::new(),
            };
            writeln!(out, "  {} {}  {}/{}:{}{why}", u.method, u.path, u.repo, u.file, u.line)?;
        }
    }
    Ok(out)
}

/// Adds the found links to the client modules' `depends_on`, so they live in git and show up on
/// machines without checkouts. Only ever adds.
fn write_links(ws: &Workspace) -> Result<()> {
    let r = apilinks::analyze(ws)?;
    let mut wanted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (client, server) in r.module_edges().into_keys() {
        wanted.entry(client).or_default().insert(server);
    }
    let unowned = r.links.iter().filter(|l| l.client_module.is_none() || l.server_module.is_none()).count();
    let mut changed = 0;
    for (id, deps) in wanted {
        let Some(m) = ws.module(&id)? else { continue };
        let added: Vec<&String> = deps.iter().filter(|d| !m.meta.depends_on.contains(d)).collect();
        if added.is_empty() {
            continue;
        }
        println!("  ~ {id}  + {}", added.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
        let depends_on = m.meta.depends_on.iter().chain(deps.iter()).cloned().collect();
        ws.upsert_module(ModulePatch { id, depends_on: Some(depends_on), ..Default::default() })?;
        changed += 1;
    }
    println!("updated depends_on of {changed} module(s) — commit with `lore sync`");
    if unowned > 0 {
        println!("{unowned} link(s) skipped: no module owns the client or server file");
    }
    Ok(())
}
