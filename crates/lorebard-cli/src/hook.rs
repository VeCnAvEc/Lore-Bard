//! Claude Code hooks. `lore hook stop` blocks the agent from finishing while the repo
//! it worked in has changes the log does not cover. It never fails: any problem
//! (no project, no git, bad input) means "let the agent stop".

use crate::context;
use anyhow::Result;
use chrono::{DateTime, Utc};
use lorebard_core::ingest::{self, Unlogged};
use lorebard_core::registry::Registry;
use lorebard_core::Workspace;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

pub fn stop(project: Option<&str>) {
    if let Ok(Some(reason)) = check_stop(project) {
        println!("{}", json!({"decision": "block", "reason": reason}));
    }
}

fn check_stop(project: Option<&str>) -> Result<Option<String>> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let input: Value = serde_json::from_str(&input).unwrap_or(json!({}));
    if input["stop_hook_active"].as_bool() == Some(true) {
        return Ok(None);
    }
    let cwd = match input["cwd"].as_str() {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir()?,
    };
    let Some(root) = resolve(project, &cwd) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let Some(repo) = ws.repo_for_dir(&cwd) else { return Ok(None) };
    let session_start = input["transcript_path"].as_str().and_then(|p| created(Path::new(p)));
    Ok(ingest::unlogged(&ws, &repo, session_start)?.map(|u| reason(&u)))
}

fn resolve(project: Option<&str>, cwd: &Path) -> Option<PathBuf> {
    if project.is_some() || std::env::var_os("LORE_ROOT").is_some() {
        return context::resolve_root(project).ok();
    }
    Workspace::find_upwards(cwd).or_else(|| Registry::load().ok()?.find_by_cwd(cwd))
}

/// When the session's transcript was created — work before that is not this agent's.
fn created(path: &Path) -> Option<DateTime<Utc>> {
    let md = std::fs::metadata(path).ok()?;
    md.created().or_else(|_| md.modified()).ok().map(DateTime::<Utc>::from)
}

fn reason(u: &Unlogged) -> String {
    let mut what = Vec::new();
    if !u.commits.is_empty() {
        what.push(format!("коммитов: {}", u.commits.len()));
    }
    if !u.dirty.is_empty() {
        what.push(format!("незакоммиченных файлов: {}", u.dirty.len()));
    }
    format!(
        "В репозитории `{}` есть изменения, не записанные в базу знаний lore ({}). Перед завершением запиши их: \
         `lore log --kind <fix|feature|refactor|decision> --title \"...\" -m <модули> --request \"<запрос пользователя>\" \
         --reason \"<почему>\" --response \"<что ответил/решил>\" --changes \"<что и где изменено>\" --agent claude-code` \
         (или MCP-инструмент lore_log_change). Если изменения не твои или не стоят записи — просто заверши работу.",
        u.repo,
        what.join(", ")
    )
}
