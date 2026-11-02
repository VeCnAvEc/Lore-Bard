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

pub const STOP_HOOK: &str = "lore hook stop";
pub const SESSION_START_HOOK: &str = "lore hook session-start";

/// Adds a command hook for `event` to Claude Code settings unless it is already there.
/// Returns whether anything changed.
fn merge_hook(settings: &mut Value, event: &str, command: &str) -> Result<bool> {
    let root = settings.as_object_mut().context("settings.json is not a JSON object")?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("`hooks` is not an object")?;
    let groups = hooks.entry(event).or_insert_with(|| json!([]));
    let groups = groups.as_array_mut().with_context(|| format!("`hooks.{event}` is not an array"))?;
    let present = groups.iter().any(|group| {
        group["hooks"]
            .as_array()
            .is_some_and(|hs| hs.iter().any(|h| h["command"].as_str().map(str::trim) == Some(command)))
    });
    if !present {
        groups.push(json!({"hooks": [{"type": "command", "command": command}]}));
    }
    Ok(!present)
}

/// Adds the lore Stop hook to Claude Code settings unless it is already there.
pub fn merge_stop_hook(settings: &mut Value) -> Result<bool> {
    merge_hook(settings, "Stop", STOP_HOOK)
}

/// Adds the lore SessionStart hook; no matcher, so it runs on every session source.
pub fn merge_session_start_hook(settings: &mut Value) -> Result<bool> {
    merge_hook(settings, "SessionStart", SESSION_START_HOOK)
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
    let stop = merge_stop_hook(&mut settings)?;
    let session_start = merge_session_start_hook(&mut settings)?;
    let changed = stop || session_start;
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
        assert_eq!(v["hooks"]["PreToolUse"], existing["hooks"]["PreToolUse"]);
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
                "SessionStart": [{"hooks": [{"type": "command", "command": SESSION_START_HOOK}]}]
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
    fn hooks_refuse_settings_of_the_wrong_shape() {
        let mut bad = json!({"hooks": {"SessionStart": "nope"}});
        assert!(merge_session_start_hook(&mut bad).is_err());
    }
}
