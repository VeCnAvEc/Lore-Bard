//! `lore api`: HTTP links between repos, unused endpoints and calls that hit no route.

use crate::context;
use anyhow::Result;
use lorebard_core::apilinks::{self, ApiReport};
use lorebard_core::apiparams::{Field, Known, ParamSet};
use lorebard_core::model::ModulePatch;
use lorebard_core::Workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Debug, Default, Clone, Copy)]
pub struct View {
    pub unused: bool,
    pub unmatched: bool,
    /// Every route with its parameters and callers, instead of the links.
    pub endpoints: bool,
}

pub fn run(project: Option<&str>, view: View, json: bool, module: Option<&str>, write: bool) -> Result<()> {
    let ws = context::open(project)?;
    if write {
        return write_links(&ws);
    }
    if json && view.endpoints {
        println!("{}", serde_json::to_string_pretty(&endpoints_of(&ws, module)?)?);
    } else if json {
        println!("{}", serde_json::to_string_pretty(&filtered(&ws, module)?)?);
    } else {
        print!("{}", report(&ws, view, module)?);
    }
    Ok(())
}

fn inside(id: &Option<String>, m: &str) -> bool {
    id.as_deref().is_some_and(|id| id == m || id.starts_with(&format!("{m}/")))
}

fn endpoints_of(ws: &Workspace, module: Option<&str>) -> Result<apilinks::EndpointsReport> {
    let mut r = apilinks::endpoints(ws)?;
    if let Some(m) = module {
        r.endpoints.retain(|e| inside(&e.module, m));
    }
    Ok(r)
}

fn fields(list: &[Field]) -> String {
    let one = |f: &Field| {
        let mark = if f.optional == Some(true) { "?" } else { "" };
        match &f.ty {
            Some(ty) => format!("{}{mark}: {ty}", f.name),
            None => format!("{}{mark}", f.name),
        }
    };
    list.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// `body CreateDto { a: string, b? }`, or why the shape is unknown; nothing when there is none.
fn param_set(label: &str, set: &ParamSet) -> Option<String> {
    let dto = set.dto.as_ref().map(|d| format!(" {d}")).unwrap_or_default();
    let why = set.note.as_deref().unwrap_or("shape not readable");
    match set.status {
        Known::None => None,
        Known::Known => Some(format!("{label}{dto} {{ {} }}", fields(&set.fields))),
        Known::Partial => Some(format!("{label}{dto} {{ {}, … }}  [rest unknown: {why}]", fields(&set.fields))),
        Known::Unknown => Some(format!("{label}{dto}  [unknown: {why}]")),
    }
}

/// Every route with what its handler reads and how many client calls reach it.
fn endpoints_report(ws: &Workspace, module: Option<&str>) -> Result<String> {
    let r = endpoints_of(ws, module)?;
    let mut out = String::new();
    writeln!(out, "Endpoints: {}", r.endpoints.len())?;
    if let Some(note) = &r.callers_note {
        writeln!(out, "  {note}")?;
    }
    for e in &r.endpoints {
        let tag = e.external.as_ref().map(|x| format!("  [{x}]")).unwrap_or_default();
        writeln!(
            out,
            "{} {}  {}  {}/{}:{}  ← {} call(s){tag}",
            e.method,
            e.path,
            e.handler,
            e.repo,
            e.file,
            e.line,
            e.callers.len()
        )?;
        let p = &e.params;
        let mut parts: Vec<String> = Vec::new();
        if !p.path.is_empty() {
            parts.push(format!("path {{ {} }}", fields(&p.path)));
        }
        parts.extend(param_set("query", &p.query));
        parts.extend(param_set("body", &p.body));
        if !p.headers.is_empty() {
            parts.push(format!("headers {{ {} }}", fields(&p.headers)));
        }
        if p.upload {
            parts.push("file upload".into());
        }
        if p.raw_request {
            parts.push("takes the raw request".into());
        }
        for part in parts {
            writeln!(out, "    {part}")?;
        }
    }
    Ok(out)
}

fn filtered(ws: &Workspace, module: Option<&str>) -> Result<ApiReport> {
    let mut r = apilinks::analyze(ws)?;
    if let Some(m) = module {
        let inside = |id: &Option<String>| inside(id, m);
        r.links.retain(|l| inside(&l.client_module) || inside(&l.server_module));
        r.unused.retain(|u| inside(&u.module));
        r.unmatched.retain(|u| inside(&u.module));
    }
    Ok(r)
}

/// The report as text, for `lore api` and the `lore_api` MCP tool.
pub fn report(ws: &Workspace, view: View, module: Option<&str>) -> Result<String> {
    if view.endpoints {
        return endpoints_report(ws, module);
    }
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
