//! Installs agent integrations: a Claude Code skill and a Codex AGENTS.md section.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SKILL: &str = r#"---
name: lore
description: Project memory across repos. Use at the START of any coding task in a repository that belongs to a lore project (back/front/admin of one app) to load the project context, and AFTER every completed fix, feature, refactor or decision to record the request, the reason and the changes. Also use when the user says "lore", "контекст проекта", "база знаний", "запиши в лог", or asks how a module works or why something was changed.
---

# Lore Bard — project memory

The project's knowledge lives in a separate *context repo* (markdown + git), shared by every
machine and every agent. `lore` resolves the right project from the current directory.
If the `lore_*` MCP tools are available, prefer them; otherwise use the CLI.

## 1. Before you start

- `lore tell --for "<the user's request>"` — start here: only the modules relevant to the task
  (in full, with neighbours) and the past changes that matter, within ~4000 tokens (`--budget N`).
- `lore brief --files <path>[,<path>]` — context for the files you are about to edit;
  `lore which <path>` — which module owns a file.
- `lore search <words>` — ranked search of earlier fixes / explanations ("why is X like this?").
- `lore module show <id>` — one module doc. `lore brief` — the full map (large; rarely needed).

Focused briefs open with the **open risks** of their modules: verified problems in the code, most
severe first. Read them before editing — `lore risk show <id>` has the problem, how it shows up
and what to do. Don't build on top of a critical or high risk without telling the user.

MCP: `lore_brief` with `task` / `files`, `lore_which`, `lore_search`, `lore_risks`.

With `lore install --hooks` some of this arrives by itself, as "Lore Bard: ..." context: a project
map at session start, a short brief of the modules a user prompt matches, and a hint (summary,
open risks) before your first edit of a module. It is a starting point, shown once per module per
session — run `lore tell --for` when the task is larger than that.

Subagents get the project map and a brief for their task the same way. A subagent does not write
the log: it reports what it changed and why, and the agent that started it records the change.

If the command says no project is found, ask the user which project this repo belongs to
(`lore projects`), then `lore repo add <name> --path .` inside the context repo or pass `--project`.

## 2. After each completed change

Record it — one entry per logical change, written for a future agent with no context:

```
lore log --kind fix --title "Short imperative title" -m back/auth,front/login \
  --request "What the user asked, close to their words" \
  --reason "Why it was needed / root cause" \
  --changes "What changed and where (files, functions, migrations)" \
  --agent claude-code
```

kinds: fix, feature, refactor, decision, incident, note. Module ids are `<repo>/<name>`
(see `lore module list`). For long text use `--body-file <file>` or `--stdin`.

If the change fixes a risk, close it: `lore risk set <id> --status fixed`.

When you verify a problem in the code that you are not fixing now, record it (check the code first —
risks are facts, not suspicions):

```
lore risk add --title "Short description" --severity high -m back/auth \
  --files repo-dir/src/auth.ts:42 --problem "..." --symptoms "..." --fix "..."
```

severity: critical, high, medium, low. `lore risk list [-m id] [--status open]` shows what is known.

## 3. Keep the module map true

When you learn how a module works or find a new dependency, update its doc:

```
lore module set back/auth --summary "JWT auth + sessions" --depends-on back/db,back/redis
lore module path back/auth   # file to edit for the full description
```

A good module doc has: Purpose, Key files, How it works, Gotchas. Keep it short and factual.

When you finish work on a module that has no doc yet (`lore log` answers "no docs yet", or the doc
is an empty stub), the Stop hook asks you to describe it — once per module per session. Do it then:
you know the module better at that moment than any later reader will.

## 4. Keep it from going stale

- `lore stale` — modules whose code changed after their doc; refresh those docs you touched.
- `lore refresh [module]` — for a stale module, prints the doc, the commits and the diff since it was
  updated. Draft the update and show it to the human; save it with `lore module set` only after they
  accept. lore never edits docs by itself.
- `lore impact [--staged] [--base <ref>] [paths]` — before a commit or review: modules a change
  touches, their dependents across repos, past fixes there, stale docs and open risks.
- `lore refresh [module]` — for a stale module, prints the doc, the commits and the diff since it was
  updated. Draft the update and show it to the human; save it with `lore module set` only after they
  accept. lore never edits docs by itself.
- `lore impact [--staged] [--base <ref>] [paths]` — before a commit or review: modules a change
  touches, their dependents across repos, past fixes there, stale docs and open risks.
- `lore ingest [repo]` — turns commits nobody logged into draft entries (tags `draft,ingested`);
  `--dry-run` first. Fill in the `## Request` / `## Reason` of drafts you know about.
- `lore doctor` — health report (unknown module ids, missing dependencies, broken frontmatter, ...).
  Fix its errors when you can.

## 5. Finish

`lore sync` commits and pushes the context repo so other machines get it.

If the project turned on sync after every entry (`lore sync --on-log on`), `lore log` and
`lore_log_change` do this themselves and say so ("auto-sync: ..."). When they report
"auto-sync failed", the entry is still saved — tell the user, and run `lore sync` later.
"#;

const CODEX_START: &str = "<!-- lore:start -->";
const CODEX_END: &str = "<!-- lore:end -->";

const CODEX_SECTION: &str = r#"## Project memory (lore)

Repos here may belong to a lore project — a shared knowledge base in a separate context repo.
- At the start of a task run `lore tell --for "<the user's request>"` (or `lore brief --files <paths>`
  for the files you touch; `lore which <path>` names a file's module).
- After every completed change run `lore log --kind <fix|feature|refactor|decision> --title "..." -m <ids>
  --request "<user request>" --reason "<why>" --changes "<what/where>" --agent codex`.
- Briefs list the open risks of their modules: read them before editing (`lore risk show <id>`). Close
  one you fixed with `lore risk set <id> --status fixed`; record a verified problem with `lore risk add`.
- Update module docs with `lore module set <id> --summary ... --depends-on ...`; finish with `lore sync`.
- If `lore` reports no project, ignore this section."#;

fn home() -> Result<PathBuf> {
    dirs::home_dir().context("cannot determine home directory")
}

/// Claude Code config dir: `--claude-dir` > `LORE_CLAUDE_DIR` > `~/.claude`.
pub fn claude_dir(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(d) = explicit {
        return Ok(d.to_path_buf());
    }
    match std::env::var_os("LORE_CLAUDE_DIR").filter(|v| !v.is_empty()) {
        Some(d) => Ok(PathBuf::from(d)),
        None => Ok(home()?.join(".claude")),
    }
}

/// One hook `lore install --hooks` adds to Claude Code settings.
pub struct HookSpec {
    pub event: &'static str,
    pub command: &'static str,
    /// What the event is filtered on (tool names for `PreToolUse`); `None` = every occurrence.
    pub matcher: Option<&'static str>,
    /// Seconds Claude Code waits for the hook; `None` = its default.
    pub timeout: Option<u64>,
}

pub const STOP_HOOK: &str = "lore hook stop";
pub const SESSION_START_HOOK: &str = "lore hook session-start";
pub const USER_PROMPT_HOOK: &str = "lore hook user-prompt";
pub const PRE_TOOL_USE_HOOK: &str = "lore hook pre-tool-use";
/// The tools `lore hook pre-tool-use` acts on (see `hook::EDIT_TOOLS` and `hook::AGENT_TOOLS`).
pub const PRE_TOOL_USE_MATCHER: &str = "Edit|Write|MultiEdit|NotebookEdit|Agent|Task";
pub const SUBAGENT_START_HOOK: &str = "lore hook subagent-start";
/// Hooks that only add context get a short timeout: a stuck one must not hold the agent.
const CONTEXT_TIMEOUT: Option<u64> = Some(15);

pub const HOOKS: &[HookSpec] = &[
    HookSpec { event: "Stop", command: STOP_HOOK, matcher: None, timeout: None },
    // No matcher, so it runs on every session source.
    HookSpec { event: "SessionStart", command: SESSION_START_HOOK, matcher: None, timeout: None },
    HookSpec { event: "UserPromptSubmit", command: USER_PROMPT_HOOK, matcher: None, timeout: CONTEXT_TIMEOUT },
    HookSpec {
        event: "PreToolUse",
        command: PRE_TOOL_USE_HOOK,
        matcher: Some(PRE_TOOL_USE_MATCHER),
        timeout: CONTEXT_TIMEOUT,
    },
    // No matcher: every agent type.
    HookSpec { event: "SubagentStart", command: SUBAGENT_START_HOOK, matcher: None, timeout: CONTEXT_TIMEOUT },
];

/// Adds a command hook to Claude Code settings unless it is already there; an installed hook
/// whose matcher is out of date gets the current one. Returns whether anything changed.
pub fn merge_hook(settings: &mut Value, spec: &HookSpec) -> Result<bool> {
    let event = spec.event;
    let root = settings.as_object_mut().context("settings.json is not a JSON object")?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("`hooks` is not an object")?;
    let groups = hooks.entry(event).or_insert_with(|| json!([]));
    let groups = groups.as_array_mut().with_context(|| format!("`hooks.{event}` is not an array"))?;
    let ours = |h: &Value| h["command"].as_str().map(str::trim) == Some(spec.command);
    let installed = groups.iter_mut().find(|g| g["hooks"].as_array().is_some_and(|hs| hs.iter().any(ours)));
    let Some(group) = installed else {
        let mut hook = json!({"type": "command", "command": spec.command});
        if let Some(t) = spec.timeout {
            hook["timeout"] = json!(t);
        }
        let mut group = json!({"hooks": [hook]});
        if let Some(m) = spec.matcher {
            group = json!({"matcher": m, "hooks": group["hooks"]});
        }
        groups.push(group);
        return Ok(true);
    };
    // A group shared with someone else's hook keeps the matcher its owner gave it.
    let alone = group["hooks"].as_array().is_some_and(|hs| hs.len() == 1);
    match spec.matcher {
        Some(m) if alone && group["matcher"].as_str() != Some(m) => {
            group["matcher"] = json!(m);
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Installs the lore hooks into `<dir>/settings.json`, keeping everything else intact.
pub fn hooks(dir: &Path) -> Result<(PathBuf, bool)> {
    let path = dir.join("settings.json");
    let mut settings: Value = match std::fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => {
            serde_json::from_str(&text).with_context(|| format!("parse {} — fix it by hand first", path.display()))?
        }
        _ => json!({}),
    };
    let mut changed = false;
    for spec in HOOKS {
        changed |= merge_hook(&mut settings, spec)?;
    }
    if changed {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&path, serde_json::to_string_pretty(&settings)? + "\n")?;
    }
    Ok((path, changed))
}

pub fn claude(dir: &Path) -> Result<PathBuf> {
    let path = dir.join("skills").join("lore").join("SKILL.md");
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, SKILL)?;
    Ok(path)
}

pub fn codex() -> Result<PathBuf> {
    let path = home()?.join(".codex").join("AGENTS.md");
    std::fs::create_dir_all(path.parent().unwrap())?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let block = format!("{CODEX_START}\n{CODEX_SECTION}\n{CODEX_END}");
    let updated = match (existing.find(CODEX_START), existing.find(CODEX_END)) {
        (Some(s), Some(e)) if e > s => format!("{}{block}{}", &existing[..s], &existing[e + CODEX_END.len()..]),
        _ if existing.trim().is_empty() => format!("{block}\n"),
        _ => format!("{}\n\n{block}\n", existing.trim_end()),
    };
    std::fs::write(&path, updated)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_hook_merge_is_idempotent_and_preserving() {
        let dir = std::env::temp_dir().join(format!("lore-test-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let existing = json!({
            "model": "opus",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "echo bye"}]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "x"}]}]
            }
        });
        std::fs::write(dir.join("settings.json"), existing.to_string()).unwrap();
        assert!(hooks(&dir).unwrap().1);
        assert!(!hooks(&dir).unwrap().1, "second install changes nothing");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["hooks"]["PreToolUse"][0], existing["hooks"]["PreToolUse"][0], "a foreign hook is kept as is");
        assert_eq!(v["hooks"]["PreToolUse"][1]["matcher"], PRE_TOOL_USE_MATCHER);
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[1]["hooks"][0]["command"], STOP_HOOK);

        let fresh = dir.join("fresh");
        assert!(hooks(&fresh).unwrap().1);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(fresh.join("settings.json")).unwrap()).unwrap();
        assert_eq!(
            v,
            json!({"hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": STOP_HOOK}]}],
                "SessionStart": [{"hooks": [{"type": "command", "command": SESSION_START_HOOK}]}],
                "UserPromptSubmit": [{"hooks": [{"type": "command", "command": USER_PROMPT_HOOK, "timeout": 15}]}],
                "PreToolUse": [{"matcher": PRE_TOOL_USE_MATCHER, "hooks": [
                    {"type": "command", "command": PRE_TOOL_USE_HOOK, "timeout": 15}]}],
                "SubagentStart": [{"hooks": [{"type": "command", "command": SUBAGENT_START_HOOK, "timeout": 15}]}]
            }})
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn session_start_hook_merge_is_idempotent_and_preserving() {
        let dir = tempfile::tempdir().unwrap();
        // An install from before this hook existed, next to someone else's SessionStart hook.
        let existing = json!({
            "theme": "dark",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": STOP_HOOK}]}],
                "SessionStart": [{"matcher": "startup", "hooks": [{"type": "command", "command": "echo hi"}]}]
            }
        });
        let file = dir.path().join("settings.json");
        std::fs::write(&file, existing.to_string()).unwrap();
        assert!(hooks(dir.path()).unwrap().1, "the missing hook is added");
        assert!(!hooks(dir.path()).unwrap().1, "second install changes nothing");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["hooks"]["Stop"], existing["hooks"]["Stop"], "not added twice");
        let start = v["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(start.len(), 2);
        assert_eq!(start[0], existing["hooks"]["SessionStart"][0]);
        assert_eq!(start[1]["hooks"][0]["command"], SESSION_START_HOOK);
    }

    #[test]
    fn an_older_install_is_upgraded_in_place() {
        let dir = tempfile::tempdir().unwrap();
        // What lore wrote before it knew about subagents.
        let old = json!({"hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": STOP_HOOK}]}],
            "PreToolUse": [{"matcher": "Edit|Write|MultiEdit|NotebookEdit", "hooks": [
                {"type": "command", "command": PRE_TOOL_USE_HOOK, "timeout": 15}]}]
        }});
        std::fs::write(dir.path().join("settings.json"), old.to_string()).unwrap();
        assert!(hooks(dir.path()).unwrap().1);
        assert!(!hooks(dir.path()).unwrap().1);
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("settings.json")).unwrap()).unwrap();
        let pre = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!((pre.len(), &pre[0]["matcher"]), (1, &json!(PRE_TOOL_USE_MATCHER)));
        for spec in HOOKS {
            let groups = v["hooks"][spec.event].as_array().unwrap();
            assert_eq!(groups.len(), 1, "{}", spec.event);
            assert_eq!(groups[0]["hooks"][0]["command"], spec.command);
        }
    }

    #[test]
    fn hooks_refuse_settings_of_the_wrong_shape() {
        let mut bad = json!({"hooks": {"SessionStart": "nope"}});
        assert!(HOOKS.iter().any(|spec| merge_hook(&mut bad, spec).is_err()));
    }

    #[test]
    fn matcher_of_an_installed_hook_follows_the_spec() {
        let spec = |matcher| HookSpec { event: "PreToolUse", command: "lore hook x", matcher, timeout: Some(5) };
        let mut v =
            json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "y"}]}]}});
        assert!(merge_hook(&mut v, &spec(Some("Edit"))).unwrap());
        let ours = json!({"matcher": "Edit", "hooks": [{"type": "command", "command": "lore hook x", "timeout": 5}]});
        assert_eq!(v["hooks"]["PreToolUse"][1], ours);
        assert!(!merge_hook(&mut v, &spec(Some("Edit"))).unwrap(), "idempotent");
        // An install from an older lore is upgraded in place, not duplicated.
        assert!(merge_hook(&mut v, &spec(Some("Edit|Write"))).unwrap());
        let groups = v["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(
            (groups.len(), &groups[0]["matcher"], &groups[1]["matcher"]),
            (2, &json!("Bash"), &json!("Edit|Write"))
        );
        // Sharing a group with a foreign hook: its matcher is not ours to change.
        let mut shared = json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
            {"type": "command", "command": "y"}, {"type": "command", "command": "lore hook x"}]}]}});
        let before = shared.clone();
        assert!(!merge_hook(&mut shared, &spec(Some("Edit"))).unwrap());
        assert_eq!(shared, before);
    }
}
