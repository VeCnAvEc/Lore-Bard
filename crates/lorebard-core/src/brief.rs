//! Renders a compact markdown briefing that gets an AI agent up to speed on the project.

use crate::model::{Entry, Module, Risk};
use crate::Workspace;
use anyhow::Result;
use std::collections::BTreeMap;

pub struct BriefOptions {
    /// Module ids to include in full, with their history.
    pub focus: Vec<String>,
    /// How many recent log entries to list.
    pub recent: usize,
}

impl Default for BriefOptions {
    fn default() -> Self {
        Self { focus: vec![], recent: 15 }
    }
}

const FOCUS_HISTORY: usize = 10;
const MAX_RISKS: usize = 15;

pub(crate) fn strip_h1(body: &str) -> &str {
    match body.trim_start().strip_prefix("# ") {
        Some(rest) => rest.split_once('\n').map(|(_, b)| b.trim_start()).unwrap_or(""),
        None => body.trim_start(),
    }
}

pub(crate) fn entry_line(e: &Entry) -> String {
    let modules = if e.meta.modules.is_empty() { String::new() } else { format!(" · {}", e.meta.modules.join(", ")) };
    format!(
        "- {} · {} · **{}**{modules} · `{}`\n",
        e.meta.date.format("%Y-%m-%d"),
        e.meta.kind,
        e.meta.title,
        e.meta.id
    )
}

pub fn render(ws: &Workspace, opts: &BriefOptions) -> Result<String> {
    let modules = ws.modules()?;
    let entries = ws.entries()?;
    let risks: Vec<Risk> = ws.risks()?.into_iter().filter(Risk::is_open).collect();
    let project = &ws.manifest.project;
    let mut out = format!("# {} — project context\n\n", project.name);
    if !project.description.is_empty() {
        out += &format!("{}\n\n", project.description);
    }
    out += &format!(
        "> Source of truth: context repo `{}`. Record every change you make (see the last section).\n\n",
        ws.root.display()
    );

    out += "## Repositories\n\n";
    if ws.manifest.repos.is_empty() {
        out += "_No repos linked yet (`lore repo add`)._\n";
    }
    for r in &ws.manifest.repos {
        out += &format!("- **{}**", r.name);
        if !r.description.is_empty() {
            out += &format!(" — {}", r.description);
        }
        if !r.stack.is_empty() {
            out += &format!(" · stack: {}", r.stack.join(", "));
        }
        if let Some(url) = &r.url {
            out += &format!(" · {url}");
        }
        match ws.repo_path(&r.name) {
            Some(p) => out += &format!(" · local: `{}`", p.display()),
            None => out += " · not cloned on this machine",
        }
        out += "\n";
    }

    out += &format!("\n## Modules ({})\n", modules.len());
    let mut by_repo: BTreeMap<&str, Vec<&Module>> = BTreeMap::new();
    for m in &modules {
        by_repo.entry(m.meta.repo.as_deref().unwrap_or("shared")).or_default().push(m);
    }
    for (repo, list) in &by_repo {
        out += &format!("\n### {repo}\n\n");
        for m in list {
            out += &format!("- `{}` **{}**", m.meta.id, m.meta.title);
            if !m.meta.summary.is_empty() {
                out += &format!(" — {}", m.meta.summary);
            }
            if !m.meta.depends_on.is_empty() {
                out += &format!(" → {}", m.meta.depends_on.join(", "));
            }
            out += "\n";
        }
    }

    if opts.focus.is_empty() && !risks.is_empty() {
        out += &format!("\n## Open risks ({})\n\n", risks.len());
        out.extend(risks.iter().take(MAX_RISKS).map(|r| r.line()));
        if risks.len() > MAX_RISKS {
            out += &format!("\n{} more: `lore risk list --status open`.\n", risks.len() - MAX_RISKS);
        }
    }

    for id in &opts.focus {
        let Some(m) = modules.iter().find(|m| &m.meta.id == id) else {
            out += &format!("\n## Focus: `{id}`\n\n_No such module documented yet._\n");
            continue;
        };
        out += &format!("\n## Focus: `{}` — {}\n\n", m.meta.id, m.meta.title);
        out += &format!("File: `{}`", m.file);
        if !m.meta.paths.is_empty() {
            out += &format!(" · code: {}", m.meta.paths.join(", "));
        }
        out += "\n";
        if !m.meta.depends_on.is_empty() {
            out += &format!("Depends on: {}\n", m.meta.depends_on.join(", "));
        }
        let used_by: Vec<&str> =
            modules.iter().filter(|o| o.meta.depends_on.contains(&m.meta.id)).map(|o| o.meta.id.as_str()).collect();
        if !used_by.is_empty() {
            out += &format!("Used by: {}\n", used_by.join(", "));
        }
        out += &format!("\n{}\n", strip_h1(&m.body).trim_end());

        let open: Vec<&Risk> = risks.iter().filter(|r| r.touches(&m.meta.id)).collect();
        if !open.is_empty() {
            out += &format!("\n### Open risks of `{}`\n\n", m.meta.id);
            out.extend(open.iter().map(|r| r.line()));
        }

        let history: Vec<&Entry> =
            entries.iter().filter(|e| e.meta.modules.contains(&m.meta.id)).take(FOCUS_HISTORY).collect();
        if !history.is_empty() {
            out += &format!("\n### History of `{}`\n", m.meta.id);
            for e in history {
                out += &format!("\n#### {} · {} · {}\n\n", e.meta.date.format("%Y-%m-%d"), e.meta.kind, e.meta.title);
                let body = format!("\n{}", strip_h1(&e.body)).replace("\n## ", "\n##### ");
                out += &format!("{}\n", body.trim());
            }
        }
    }

    out += &format!("\n## Recent changes ({} total)\n\n", entries.len());
    if entries.is_empty() {
        out += "_Nothing recorded yet._\n";
    }
    for e in entries.iter().take(opts.recent) {
        out += &entry_line(e);
    }

    out += "\n## Recording your work\n\n\
        After each completed fix / feature / refactor / decision, record it:\n\n\
        ```\nlore log --kind fix --title \"...\" -m <module-id>[,<id>] \\\n  --request \"what the user asked\" --reason \"why / root cause\" --changes \"what changed, files\"\n```\n\n\
        Or use the MCP tool `lore_log_change`. Keep module docs current with `lore module set <id> --summary ...` \
        (MCP: `lore_upsert_module`). Details: `lore module show <id>`, `lore search <words>`.\n";
    Ok(out)
}
