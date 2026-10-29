//! Installs agent integrations: a Claude Code skill and a Codex AGENTS.md section.

use anyhow::{Context, Result};
use std::path::PathBuf;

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

MCP: `lore_brief` with `task` / `files`, `lore_which`, `lore_search`.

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

## 3. Keep the module map true

When you learn how a module works or find a new dependency, update its doc:

```
lore module set back/auth --summary "JWT auth + sessions" --depends-on back/db,back/redis
lore module path back/auth   # file to edit for the full description
```

A good module doc has: Purpose, Key files, How it works, Gotchas. Keep it short and factual.

## 4. Finish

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
- Update module docs with `lore module set <id> --summary ... --depends-on ...`; finish with `lore sync`.
- If `lore` reports no project, ignore this section."#;

fn home() -> Result<PathBuf> {
    dirs::home_dir().context("cannot determine home directory")
}

pub fn claude() -> Result<PathBuf> {
    let path = home()?.join(".claude").join("skills").join("lore").join("SKILL.md");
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
