//! Claude Code hooks. `lore hook stop` blocks the agent from finishing while the repo
//! it worked in has changes the log does not cover, and asks it — once per module per session —
//! to describe the modules it worked on that have no doc yet. It never fails: any problem
//! (no project, no git, bad input) means "let the agent stop". `lore hook session-start` gives
//! every session a small map of the project, so nobody has to remember the skill.
//! `lore hook user-prompt` adds a short brief for the modules a prompt matches: agents rarely
//! ask for context themselves, so it is pushed to them. `lore hook pre-tool-use` does the same
//! for the first edit of a module: its summary and open risks, without touching the edit itself.
//! Subagents start with an empty context, so `lore hook subagent-start` gives them the project
//! map and a brief for their task. The `SubagentStart` event carries no task, so the PreToolUse
//! hook notes the prompt of each `Agent` call and the subagent that starts next picks it up.

use crate::context;
use crate::session::{self, Session};
use anyhow::Result;
use chrono::{DateTime, SubsecRound, Utc};
use lorebard_core::focus::estimate_tokens;
use lorebard_core::gitlog::{self, RepoLoc};
use lorebard_core::ingest::{self, Unlogged};
use lorebard_core::model::Module;
use lorebard_core::push;
use lorebard_core::registry::Registry;
use lorebard_core::util::clip;
use lorebard_core::util::normalize_module_id;
use lorebard_core::Workspace;
use lorebard_core::{health, impact};
use serde_json::{json, Value};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn stop(project: Option<&str>) {
    if let Ok(Some(reason)) = check_stop(project) {
        println!("{}", json!({"decision": "block", "reason": reason}));
    }
}

fn check_stop(project: Option<&str>) -> Result<Option<String>> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let input: Value = serde_json::from_str(&input).unwrap_or(json!({}));
    // Already continuing because of a stop hook: the log request is not repeated.
    let active = input["stop_hook_active"].as_bool() == Some(true);
    let cwd = match input["cwd"].as_str() {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir()?,
    };
    let Some(root) = resolve(project, &cwd) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let Some((repo, checkout)) = ws.checkout_for_dir(&cwd) else { return Ok(None) };
    let session_start = input["transcript_path"].as_str().and_then(|p| created(Path::new(p)));
    let unlogged = ingest::unlogged_in(&ws, &repo, Some(&checkout), session_start)?;
    let undescribed = undescribed_modules(&ws, &repo, &checkout, unlogged.as_ref(), session_start).unwrap_or_default();
    // One request per module per session. Without a session id there is nothing to remember it in,
    // so only the first stop of a turn asks.
    let to_describe = match Session::update(&input, |s| s.ask_docs(&undescribed, MAX_DOC_REQUESTS)) {
        Some(new) => new,
        None if active => vec![],
        None => undescribed.into_iter().take(MAX_DOC_REQUESTS).collect(),
    };
    let mut parts: Vec<String> = unlogged.filter(|_| !active).iter().map(reason).collect();
    if !to_describe.is_empty() {
        parts.push(describe_request(&to_describe));
    }
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

const MAX_DOC_REQUESTS: usize = 3;

/// Modules this session worked on that lore knows nothing about: ids its log entries name that
/// have no doc (what `lore log` reports as "no docs yet"), and modules with an empty doc that own
/// files of the unlogged changes.
fn undescribed_modules(
    ws: &Workspace,
    repo: &str,
    checkout: &Path,
    unlogged: Option<&Unlogged>,
    session_start: Option<DateTime<Utc>>,
) -> Result<Vec<String>> {
    let modules = ws.modules()?;
    let empty = |id: &str| modules.iter().find(|m| m.meta.id == id).is_none_or(health::is_undescribed);
    let mut out: Vec<String> = vec![];
    if let Some(u) = unlogged {
        let loc = RepoLoc::new(checkout)?;
        let of_repo: Vec<&Module> = modules.iter().filter(|m| m.meta.repo.as_deref() == Some(repo)).collect();
        let map = gitlog::PathMap::new(&loc, &of_repo);
        let files = u.commits.iter().flat_map(|c| &c.files).chain(&u.dirty);
        out.extend(files.filter_map(|f| map.module_of(f)).map(String::from));
    }
    // Entries are dated to the second, so the session start is compared at that precision.
    if let Some(start) = session_start.map(|s| s.trunc_subsecs(0)) {
        let logged = ws.entries()?.into_iter().filter(|e| e.meta.date >= start);
        out.extend(logged.flat_map(|e| e.meta.modules).filter_map(|m| normalize_module_id(&m).ok()));
    }
    out.retain(|id| empty(id));
    out.sort();
    out.dedup();
    Ok(out)
}

fn describe_request(ids: &[String]) -> String {
    let list = ids.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ");
    format!(
        "В базе знаний lore нет описания модулей, с которыми ты работал в этой сессии: {list}. Пока контекст свежий, \
         опиши каждый: `lore module set <id> --summary \"<одна строка: что делает модуль>\" --paths <пути в репозитории> \
         --depends-on <id модулей>`, а подробности (Purpose, Key files, How it works, Gotchas) — через `--body-file <файл>` \
         (или MCP-инструмент lore_upsert_module с полями summary, paths, depends_on, body). Пиши только то, что проверил \
         по коду. Просьба разовая: если модуль не твой или описывать нечего — просто заверши работу."
    )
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

/// Hard ceiling of the session context, whatever the project contains.
const MAX_CONTEXT_TOKENS: usize = 500;
const MAX_REPOS: usize = 8;
const MAX_RISKS: usize = 3;
const MAX_INPUT: u64 = 1 << 20;
const STDIN_WAIT: Duration = Duration::from_secs(2);

const HOW_TO_START: &str =
    "Before working on a task, run `lore tell --for \"<the user's request>\"` (MCP: `lore_brief` \
with `task`): it gives the relevant modules, their neighbours and past changes. `lore which <path>` names a file's \
module; `lore impact` shows what a change affects.\n";
const HOW_TO_LOG: &str =
    "After each completed change you must record it: `lore log --kind <fix|feature|refactor|decision> \
--title \"...\" -m <module ids> --request \"<user's request>\" --reason \"<why>\" --changes \"<what, where>\" --agent \
claude-code` (MCP: `lore_log_change`).\n";

/// Prints the context a hook adds for `event`. Never fails or blocks: any problem (an error, a
/// panic) means no output and exit 0.
fn add_context(event: &str, context: impl FnOnce() -> Result<Option<String>> + std::panic::UnwindSafe) {
    let text = std::panic::catch_unwind(|| context().ok().flatten());
    if let Ok(Some(text)) = text {
        let out = json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": text}});
        let _ = writeln!(std::io::stdout(), "{out}");
    }
}

/// SessionStart hook: a small map of the project.
pub fn session_start(project: Option<&str>) {
    add_context("SessionStart", || session_context(project));
}

/// UserPromptSubmit hook: a short brief for the modules the prompt matches.
pub fn user_prompt(project: Option<&str>) {
    add_context("UserPromptSubmit", || prompt_context(project));
}

/// Tools that write a file; their input names it in `file_path` (`notebook_path` for notebooks).
pub const EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// PreToolUse hook: a hint for the first edit of a module in the session. It only adds context —
/// no permission decision, so the edit goes on exactly as it would without the hook.
pub fn pre_tool_use(project: Option<&str>) {
    add_context("PreToolUse", || tool_context(project));
}

/// The tool that starts a subagent (`Task` in older Claude Code).
pub const AGENT_TOOLS: &[&str] = &["Agent", "Task"];
/// The agent type of an `Agent` call that names none.
const DEFAULT_AGENT: &str = "general-purpose";

fn tool_context(project: Option<&str>) -> Result<Option<String>> {
    let input = hook_input();
    let tool = input["tool_name"].as_str().unwrap_or_default();
    let args = &input["tool_input"];
    if AGENT_TOOLS.contains(&tool) {
        // Nothing to say to the caller; the subagent gets its brief when it starts.
        if let Some(prompt) = args["prompt"].as_str().filter(|p| !p.trim().is_empty()) {
            let agent = args["subagent_type"].as_str().filter(|a| !a.is_empty()).unwrap_or(DEFAULT_AGENT);
            Session::update(&input, |s| s.stash_task(agent, prompt));
        }
        return Ok(None);
    }
    if !EDIT_TOOLS.contains(&tool) {
        return Ok(None);
    }
    let Some(file) = args["file_path"].as_str().or_else(|| args["notebook_path"].as_str()) else { return Ok(None) };
    let cwd = hook_cwd(&input)?;
    let file = lorebard_core::focus::resolve_input(&cwd.join(file));
    // The edited file may sit in another repo of the project than the one the session started in.
    let Some(root) = resolve(project, &cwd).or_else(|| resolve(project, file.parent()?)) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let reader = session::reader(&input);
    let seen = Session::of_hook(&input).map(|s| s.seen(reader)).unwrap_or_default();
    let Some(hint) = push::edit_hint(&ws, &file, &seen)? else { return Ok(None) };
    Session::update(&input, |s| s.mark(reader, &hint.modules));
    Ok(Some(hint.text).filter(|t| !t.is_empty()))
}

/// SubagentStart hook: the project map and, when the `Agent` call was seen, a brief for the task.
pub fn subagent_start(project: Option<&str>) {
    add_context("SubagentStart", || subagent_context(project));
}

fn subagent_context(project: Option<&str>) -> Result<Option<String>> {
    let input = hook_input();
    let cwd = hook_cwd(&input)?;
    let Some(root) = resolve(project, &cwd) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let mut out = subagent_text(&ws, ws.repo_for_dir(&cwd).as_deref());
    let agent_type = input["agent_type"].as_str().filter(|a| !a.is_empty()).unwrap_or(DEFAULT_AGENT);
    let task = Session::update(&input, |s| s.take_task(agent_type)).flatten();
    // A subagent starts with an empty context: nothing was delivered to it yet.
    if let Some(brief) = task.and_then(|t| push::prompt_brief(&ws, &t, &Default::default()).ok().flatten()) {
        if let Some(agent) = input["agent_id"].as_str().filter(|a| !a.is_empty()) {
            Session::update(&input, |s| s.mark(agent, &brief.modules));
        }
        out += "\n";
        out += &brief.text;
    }
    Ok(Some(out))
}

fn hook_cwd(input: &Value) -> Result<PathBuf> {
    Ok(match input["cwd"].as_str() {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir()?,
    })
}

fn prompt_context(project: Option<&str>) -> Result<Option<String>> {
    let input = hook_input();
    let Some(prompt) = input["prompt"].as_str() else { return Ok(None) };
    let Some(root) = resolve(project, &hook_cwd(&input)?) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let reader = session::reader(&input);
    let seen = Session::of_hook(&input).map(|s| s.seen(reader)).unwrap_or_default();
    let Some(brief) = push::prompt_brief(&ws, prompt, &seen)? else { return Ok(None) };
    Session::update(&input, |s| s.mark(reader, &brief.modules));
    Ok(Some(brief.text))
}

/// The hook JSON from stdin; `{}` if there is none (a terminal, or a writer that hangs).
fn hook_input() -> Value {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return json!({});
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut input = String::new();
        let _ = stdin.lock().take(MAX_INPUT).read_to_string(&mut input);
        let _ = tx.send(input);
    });
    rx.recv_timeout(STDIN_WAIT).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}))
}

fn session_context(project: Option<&str>) -> Result<Option<String>> {
    let input = hook_input();
    // After `/clear` or a compaction the briefs are gone from the context: they may be told again.
    match input["source"].as_str() {
        Some("clear" | "compact") => {
            Session::update(&input, |s| s.forget(session::MAIN));
        }
        _ => {
            if let Ok(home) = lorebard_core::registry::home_dir() {
                Session::prune(&home.join("sessions"));
            }
        }
    }
    let cwd = hook_cwd(&input)?;
    let Some(root) = resolve(project, &cwd) else { return Ok(None) };
    let ws = Workspace::open(&root)?;
    let repo = ws.repo_for_dir(&cwd);
    Ok(Some(context_text(&ws, repo.as_deref())))
}

fn repos_line(ws: &Workspace) -> String {
    let repos = &ws.manifest.repos;
    let names: Vec<String> = repos
        .iter()
        .take(MAX_REPOS)
        .map(|r| match r.description.as_str() {
            "" => clip(&r.name, 30),
            d => format!("{} ({})", clip(&r.name, 30), clip(d, 40)),
        })
        .collect();
    let more = repos.len().saturating_sub(MAX_REPOS);
    let more = if more > 0 { format!(" (+{more} more)") } else { String::new() };
    format!("Repos: {}{more}.\n", clip(&names.join(", "), 300))
}

fn risks_text(ws: &Workspace, repo: Option<&str>) -> String {
    let mut critical: Vec<_> = impact::open_risks(ws).into_iter().filter(|r| r.severity == "critical").collect();
    if critical.is_empty() {
        return String::new();
    }
    if let Some(repo) = repo {
        let prefix = format!("{repo}/");
        critical.sort_by_key(|r| !r.modules.iter().any(|m| m.starts_with(&prefix)));
    }
    let mut out = format!("Open critical risks ({}):\n", critical.len());
    for r in critical.iter().take(MAX_RISKS) {
        let on = r.modules.first().map(|m| format!(" [{}]", clip(m, 40))).unwrap_or_default();
        out += &format!("- {}{on}\n", clip(&r.title, 90));
    }
    out
}

const HOW_TO_REPORT: &str = "You are a subagent: do not write the lore log yourself — say in your report what you \
changed and why, so the agent that started you records it.\n";

/// [`context_text`] for a subagent: the same map, but the log is the parent's job.
fn subagent_text(ws: &Workspace, repo: Option<&str>) -> String {
    context_text(ws, repo).replace(HOW_TO_LOG, HOW_TO_REPORT)
}

/// Each part is capped on its own, so the total cannot grow with the project.
fn context_text(ws: &Workspace, repo: Option<&str>) -> String {
    let p = &ws.manifest.project;
    let mut out = format!("Lore Bard project memory is active. Project `{}`", clip(&p.name, 60));
    if !p.description.is_empty() {
        out += &format!(" — {}", clip(&p.description, 120));
    }
    out += &format!(". Context repo: {}\n", clip(&ws.root.display().to_string(), 200));
    out += &repos_line(ws);
    if let Some(r) = repo {
        out += &format!("Current repo: `{}`.\n", clip(r, 30));
    }
    out += HOW_TO_START;
    out += HOW_TO_LOG;
    let risks = risks_text(ws, repo);
    if estimate_tokens(&out) + estimate_tokens(&risks) <= MAX_CONTEXT_TOKENS {
        out += &risks;
    }
    out
}
