//! Minimal MCP server (JSON-RPC 2.0 over stdio) exposing the knowledge base to agents.

use crate::context;
use anyhow::{Context, Result};
use lorebard_core::brief::{self, BriefOptions};
use lorebard_core::focus::{self, FocusOptions};
use lorebard_core::model::{ModulePatch, NewEntry};
use lorebard_core::{frontmatter, impact, refresh};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

const INSTRUCTIONS: &str =
    "Project memory shared across repos and machines. Call lore_brief with `task` (the user's request) \
and/or `files` at the start of a task, lore_which to find the module of a file, \
lore_log_change after every completed change (with the user's request, the reason and the changes), and \
lore_upsert_module when you learn how a module works. A brief lists the open risks of its modules: \
read them before editing (lore_risks with `id` for details).";

fn tools() -> Value {
    let ids = json!({"type": "array", "items": {"type": "string"}});
    json!([
        {
            "name": "lore_brief",
            "description": "Project context for the current task. Prefer passing `task` (the user's request in their words) \
    and/or `files` you will touch: you get only the relevant modules in full, their neighbours and the past changes that \
    matter, within a token budget. Without them it returns the full onboarding (all modules, recent changes) — large.",
            "inputSchema": {"type": "object", "properties": {
                "task": {"type": "string", "description": "What you are about to do, e.g. the user's request"},
                "files": {"type": "array", "items": {"type": "string"}, "description": "Paths you will touch (absolute or relative to cwd)"},
                "modules": {"type": "array", "items": {"type": "string"}, "description": "Module ids to focus on, e.g. back/auth"},
                "budget": {"type": "integer", "description": "Token budget of a focused brief (default 4000, 0 = unlimited)"},
                "recent": {"type": "integer", "description": "Full brief only: how many recent changes to list (default 15)"}
            }}
        },
        {
            "name": "lore_which",
            "description": "Which documented module owns each file path (longest module path prefix wins).",
            "inputSchema": {"type": "object", "properties": {
                "files": {"type": "array", "items": {"type": "string"}}
            }, "required": ["files"]}
        },
        {
            "name": "lore_list_modules",
            "description": "List all documented modules with summaries and dependencies.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "lore_get_module",
            "description": "Full doc of one module plus its recent change history.",
            "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}
        },
        {
            "name": "lore_search",
            "description": "Ranked search (BM25, Russian/English stemming, typo-tolerant) over module docs and the change log.",
            "inputSchema": {"type": "object", "properties": {
                "query": {"type": "string"}, "limit": {"type": "integer"}
            }, "required": ["query"]}
        },
        {
            "name": "lore_recent_changes",
            "description": "Recent log entries in full, optionally for one module.",
            "inputSchema": {"type": "object", "properties": {
                "module": {"type": "string"}, "limit": {"type": "integer"}
            }}
        },
        {
            "name": "lore_log_change",
            "description": "Record a completed change in the project log. Write it for a future agent with no context.",
            "inputSchema": {"type": "object", "properties": {
                "title": {"type": "string", "description": "Short imperative title"},
                "kind": {"type": "string", "enum": lorebard_core::model::ENTRY_KINDS},
                "modules": ids,
                "request": {"type": "string", "description": "What the user asked, close to their words"},
                "reason": {"type": "string", "description": "Why it was needed / root cause"},
                "response": {"type": "string", "description": "What you answered / decided, in short"},
                "changes": {"type": "string", "description": "What changed and where"},
                "notes": {"type": "string"},
                "agent": {"type": "string", "description": "e.g. claude-code, codex"},
                "commits": ids,
                "tags": ids
            }, "required": ["title", "kind", "request", "reason", "changes"]}
        },
        {
            "name": "lore_upsert_module",
            "description": "Create or update a module doc. Omitted fields stay unchanged; `body` replaces the markdown body.",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "string", "description": "<repo>/<name>, e.g. back/auth"},
                "title": {"type": "string"},
                "repo": {"type": "string"},
                "summary": {"type": "string", "description": "One line"},
                "paths": ids,
                "depends_on": ids,
                "tags": ids,
                "body": {"type": "string", "description": "Markdown: Purpose, Key files, How it works, Gotchas"}
            }, "required": ["id"]}
        },
        {
            "name": "lore_doctor",
            "description": "Health report of the knowledge base: broken frontmatter, unknown module ids, missing dependencies, duplicate commits, undescribed and stale modules.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "lore_stale",
            "description": "Modules whose code changed after their doc was last updated, with the newest commit. Refresh the docs of modules you touched.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "lore_impact",
            "description": "What a change affects: touched modules, their dependents across repos (nearest first), recent log entries and past fixes there, stale docs and open risks. Default: the working tree of the git repo at the server's cwd. Use before a commit or a review.",
            "inputSchema": {"type": "object", "properties": {
                "staged": {"type": "boolean", "description": "Only what is staged for commit"},
                "base": {"type": "string", "description": "Compare the branch with this ref (<ref>...HEAD)"},
                "paths": {"type": "array", "items": {"type": "string"}, "description": "Alone: treat these as changed. With staged or base: limit the diff to them"},
                "limit": {"type": "integer", "description": "Max dependents listed (default 15)"}
            }}
        },
        {
            "name": "lore_refresh",
            "description": "For stale modules: the current doc, the commits and a bounded diff since it was updated, with instructions. Draft the update and show it to the human; save it with lore_upsert_module only after they explicitly accept.",
            "inputSchema": {"type": "object", "properties": {
                "module": {"type": "string", "description": "Only this module id (default: the most outdated ones)"},
                "limit": {"type": "integer", "description": "Max modules shown in full (default 3)"}
            }}
        },
        {
            "name": "lore_risks",
            "description": "Verified problems in the code. Without `id`: open risks, most severe first, optionally for one module. With `id`: one risk in full (problem, symptoms, what to do).",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "string", "description": "One risk in full"},
                "module": {"type": "string", "description": "Only this module id (and its submodules)"},
                "severity": {"type": "string", "enum": lorebard_core::model::RISK_SEVERITIES},
                "status": {"type": "string", "description": "open (default), fixed, wontfix or all"}
            }}
        },
        {
            "name": "lore_dead",
            "description": "Unused code in the linked JS/TS repos: files unreachable by imports from any entry point, and exports nobody imports. Static analysis — verify before deleting.",
            "inputSchema": {"type": "object", "properties": {
                "module": {"type": "string", "description": "Only this module id (and its submodules)"}
            }}
        },
        {
            "name": "lore_api",
            "description": "HTTP dependencies between repos, which imports can't show: client call → backend route with file:line, routes no client calls, client calls that hit no route. Use it before changing an endpoint or a client call.",
            "inputSchema": {"type": "object", "properties": {
                "module": {"type": "string", "description": "Only this module id (and its submodules)"},
                "view": {"type": "string", "enum": ["all", "unused", "unmatched", "endpoints"], "description": "`endpoints`: every route with its path, query and body parameters"}
            }}
        }
    ])
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

fn list_arg<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Vec<T> {
    args.get(key).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn usize_arg(args: &Value, key: &str, default: usize) -> usize {
    args.get(key).and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(default)
}

fn call_tool(name: &str, args: &Value, project: Option<&str>) -> Result<String> {
    let ws = context::open(project)?;
    match name {
        "lore_brief" => {
            let modules: Vec<String> = list_arg(args, "modules");
            let task = str_arg(args, "task").map(String::from);
            let files: Vec<PathBuf> =
                list_arg::<String>(args, "files").iter().map(|f| focus::resolve_input(Path::new(f))).collect();
            let budget = args.get("budget").and_then(|v| v.as_u64()).map(|v| v as usize);
            if task.is_none() && files.is_empty() && budget.is_none() {
                brief::render(&ws, &BriefOptions { focus: modules, recent: usize_arg(args, "recent", 15) })
            } else {
                focus::render(&ws, &FocusOptions { task, files, modules, budget })
            }
        }
        "lore_which" => {
            let modules = ws.modules()?;
            let map = focus::PathMap::new(&ws, &modules);
            let files: Vec<String> = list_arg(args, "files");
            Ok(files
                .iter()
                .map(|f| match map.owner(&focus::resolve_input(Path::new(f))) {
                    Some(o) => {
                        format!("{f} → {} ({}; matched `{}`)\n", o.module.meta.id, o.module.meta.title, o.prefix)
                    }
                    None => format!("{f} → no module\n"),
                })
                .collect())
        }
        "lore_list_modules" => {
            let mut out = String::new();
            for m in ws.modules()? {
                out += &format!("{} — {}", m.meta.id, m.meta.title);
                if !m.meta.summary.is_empty() {
                    out += &format!(": {}", m.meta.summary);
                }
                if !m.meta.depends_on.is_empty() {
                    out += &format!(" → {}", m.meta.depends_on.join(", "));
                }
                out += "\n";
            }
            Ok(if out.is_empty() { "No modules documented yet.".into() } else { out })
        }
        "lore_get_module" => {
            let id = str_arg(args, "id").context("`id` is required")?;
            let m = ws.module(id)?.with_context(|| format!("no module `{id}`"))?;
            let mut out = frontmatter::render(&m.meta, &m.body)?;
            let history = ws.entries_for(id)?;
            if !history.is_empty() {
                out += "\n\n## Change history\n\n";
                for e in history.iter().take(15) {
                    out += &format!(
                        "- {} · {} · {} · `{}`\n",
                        e.meta.date.format("%Y-%m-%d"),
                        e.meta.kind,
                        e.meta.title,
                        e.meta.id
                    );
                }
            }
            Ok(out)
        }
        "lore_search" => {
            let query = str_arg(args, "query").context("`query` is required")?;
            let hits = ws.search(query, usize_arg(args, "limit", 20))?;
            if hits.is_empty() {
                return Ok("No matches.".into());
            }
            Ok(hits.iter().map(|h| format!("[{}] {} — {}\n    {}\n", h.kind, h.id, h.title, h.snippet)).collect())
        }
        "lore_recent_changes" => {
            let entries = match str_arg(args, "module") {
                Some(m) => ws.entries_for(m)?,
                None => ws.entries()?,
            };
            let limit = usize_arg(args, "limit", 10);
            if entries.is_empty() {
                return Ok("No changes recorded.".into());
            }
            Ok(entries
                .iter()
                .take(limit)
                .map(|e| {
                    format!(
                        "---\nid: {} · {} · {} · modules: {}\n{}\n",
                        e.meta.id,
                        e.meta.date,
                        e.meta.kind,
                        e.meta.modules.join(", "),
                        e.body.trim()
                    )
                })
                .collect())
        }
        "lore_log_change" => {
            let mut new: NewEntry = serde_json::from_value(args.clone()).context("invalid arguments")?;
            if new.author.is_none() {
                new.author = context::git_user(&ws.root);
            }
            let e = ws.add_entry(new)?;
            let shared = crate::git::sync_after_log(&ws, &e.meta.id);
            let shared = shared.unwrap_or_else(|| "Run `lore sync` to share it.".into());
            Ok(format!("Recorded {} ({}). {shared}", e.file, e.meta.id))
        }
        "lore_upsert_module" => {
            let patch: ModulePatch = serde_json::from_value(args.clone()).context("invalid arguments")?;
            let (m, created) = ws.upsert_module(patch)?;
            Ok(format!("{} {} ({})", if created { "Created" } else { "Updated" }, m.meta.id, m.file))
        }
        "lore_doctor" => Ok(lorebard_core::health::run(&ws)?.render(50)),
        "lore_stale" => crate::maint::stale_report(&ws),
        "lore_impact" => {
            let opts = impact::Options {
                staged: args.get("staged").and_then(|v| v.as_bool()).unwrap_or(false),
                base: str_arg(args, "base").map(String::from),
                paths: list_arg(args, "paths"),
                limit: args.get("limit").and_then(|v| v.as_u64()).map(|v| v as usize),
            };
            Ok(impact::analyze(&ws, &std::env::current_dir()?, &opts)?.render())
        }
        "lore_refresh" => {
            refresh::plan(&ws, str_arg(args, "module"), usize_arg(args, "limit", refresh::DEFAULT_LIMIT))?
                .render(&ws.root)
        }
        "lore_dead" => crate::maint::dead_report(&ws, str_arg(args, "module")),
        "lore_risks" => crate::risk_cmd::mcp(
            &ws,
            str_arg(args, "id"),
            str_arg(args, "module"),
            str_arg(args, "severity"),
            str_arg(args, "status"),
        ),
        "lore_api" => {
            let view = str_arg(args, "view").unwrap_or("all");
            let view = crate::apicmd::View {
                unused: view == "unused",
                unmatched: view == "unmatched",
                endpoints: view == "endpoints",
            };
            crate::apicmd::report(&ws, view, str_arg(args, "module"))
        }
        _ => anyhow::bail!("unknown tool `{name}`"),
    }
}

fn handle(method: &str, params: &Value, project: Option<&str>) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "lore", "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Ok(match call_tool(name, &args, project) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                Err(e) => json!({"content": [{"type": "text", "text": format!("Error: {e:#}")}], "isError": true}),
            })
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

pub fn run(project: Option<String>) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}});
                writeln!(stdout, "{err}")?;
                stdout.flush()?;
                continue;
            }
        };
        // Notifications (no id) need no response.
        let Some(id) = msg.get("id").cloned() else { continue };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or_default();
        let params = msg.get("params").cloned().unwrap_or(json!({}));
        let resp = match handle(method, &params, project.as_deref()) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        };
        writeln!(stdout, "{resp}")?;
        stdout.flush()?;
    }
    Ok(())
}
