mod api_write;
mod apicmd;
mod autosync;
mod context;
mod git;
mod hook;
mod install;
mod maint;
mod mcp;
mod risk_cmd;
mod serve;
mod session;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use lorebard_core::brief::{self, BriefOptions};
use lorebard_core::config::RepoSpec;
use lorebard_core::focus::{self, FocusOptions};
use lorebard_core::model::{ModulePatch, NewEntry};
use lorebard_core::registry::Registry;
use lorebard_core::{frontmatter, graph, impact, scan, Workspace};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "lore",
    version,
    about = "Lore Bard — project memory for AI agents: one knowledge base for all repos of an app"
)]
struct Cli {
    /// Project name from the registry, or path to a context repo (default: detected from cwd)
    #[arg(short, long, global = true, env = "LORE_PROJECT")]
    project: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new context repo
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Project name (default: directory name without `-context`)
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Clone an existing context repo onto this machine and register it
    Clone { url: String, dir: Option<PathBuf> },
    /// List projects registered on this machine
    Projects,
    /// Print the resolved context repo path
    Root,
    /// Manage the code repositories that make up the project
    Repo {
        #[command(subcommand)]
        cmd: RepoCmd,
    },
    /// Discover modules in linked repos and create stub docs for new ones
    Scan {
        /// Only this repo (default: all repos with a local path)
        repo: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Read and edit module docs
    Module {
        #[command(subcommand)]
        cmd: ModuleCmd,
    },
    /// Record a change: request, reason, what changed
    Log(LogArgs),
    /// List recorded changes
    Changes {
        #[arg(short, long)]
        module: Option<String>,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// Print an onboarding brief for an AI agent (alias: `tell` — the bard tells the saga)
    #[command(alias = "tell")]
    Brief {
        /// Module ids to include in full (comma-separated)
        #[arg(short, long, value_delimiter = ',')]
        module: Vec<String>,
        #[arg(long, default_value_t = 15)]
        recent: usize,
        /// Focus on a task: only the relevant modules, their neighbours and past changes
        #[arg(long = "for", value_name = "TASK")]
        task: Option<String>,
        /// Focus on the modules owning these files (comma-separated)
        #[arg(long, value_delimiter = ',', num_args = 1..)]
        files: Vec<PathBuf>,
        /// Token budget of a focused brief (default 4000 with --for/--files; 0 = unlimited)
        #[arg(long)]
        budget: Option<usize>,
    },
    /// Show which module owns each file
    Which {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Search module docs and the change log
    Search {
        #[arg(required = true)]
        query: Vec<String>,
    },
    /// Print the module dependency graph
    Graph {
        #[arg(long)]
        json: bool,
    },
    /// Serve the web UI with the module graph
    Serve {
        #[arg(long, default_value_t = 7420)]
        port: u16,
        /// Open the browser
        #[arg(long)]
        open: bool,
        /// Serve every project from the registry (also the fallback when no project resolves)
        #[arg(long)]
        all: bool,
        /// Every N minutes `git pull --rebase --autostash` the context repo (never commits or pushes)
        #[arg(long, value_name = "MINUTES")]
        sync: Option<u64>,
    },
    /// Run the MCP server on stdio (for Claude Code, Codex, ...)
    Mcp,
    /// Commit, pull and push the context repo
    Sync {
        #[arg(short, long)]
        message: Option<String>,
        /// Instead of syncing: turn the sync after every `lore log` / `lore_log_change` on or off
        #[arg(long, value_name = "on|off", conflicts_with = "message")]
        on_log: Option<OnOff>,
        /// With --on-log: only for this machine (`.lore/local.toml`), overriding `lore.toml`
        #[arg(long, requires = "on_log")]
        local: bool,
    },
    /// Install agent integrations (Claude Code skill, Codex AGENTS.md, Claude Code hooks)
    Install {
        #[arg(long)]
        claude: bool,
        #[arg(long)]
        codex: bool,
        /// Add the lore hooks (Stop, SessionStart, UserPromptSubmit, PreToolUse, SubagentStart) to Claude Code settings.json
        #[arg(long)]
        hooks: bool,
        /// Claude Code config dir (default: ~/.claude)
        #[arg(long, env = "LORE_CLAUDE_DIR")]
        claude_dir: Option<PathBuf>,
    },
    /// Import new commits of linked repos as draft log entries
    Ingest {
        /// Only this repo (default: all repos linked on this machine)
        repo: Option<String>,
        /// Start after this date (YYYY-MM-DD) or commit instead of the saved marker
        #[arg(long)]
        since: Option<String>,
        /// Max commits to look at (first run default: 20)
        #[arg(short = 'n', long)]
        limit: Option<usize>,
        #[arg(long)]
        dry_run: bool,
    },
    /// List modules whose code changed after their doc was updated
    Stale {
        #[arg(long)]
        json: bool,
    },
    /// Show what a change affects: modules, dependents across repos, past fixes, stale docs, risks
    Impact {
        /// Only what is staged for commit
        #[arg(long, conflicts_with = "base")]
        staged: bool,
        /// Compare the branch with this ref (`<ref>...HEAD`)
        #[arg(long, value_name = "REF")]
        base: Option<String>,
        /// Alone: treat these as changed. With --staged or --base: limit the diff to them
        paths: Vec<PathBuf>,
        /// Max dependents listed
        #[arg(short = 'n', long)]
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Print what an agent needs to refresh stale docs; the human accepts, `lore module set` writes
    Refresh {
        /// Only this module (default: the most outdated ones)
        module: Option<String>,
        /// Max modules shown in full
        #[arg(short = 'n', long, default_value_t = lorebard_core::refresh::DEFAULT_LIMIT)]
        limit: usize,
    },
    /// Find unused code in the linked JS/TS and Python repos: unreachable files, names nobody imports, unused npm packages
    Dead {
        /// Only this module (and its submodules)
        #[arg(short, long)]
        module: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Verified problems in the code: list, show, add, change status
    Risk {
        #[command(subcommand)]
        cmd: risk_cmd::RiskCmd,
    },
    /// Compare Claude Code sessions with and without lore, from the local transcripts (read-only)
    Usage {
        /// Only sessions active in the last N days
        #[arg(long)]
        days: Option<u32>,
        /// Claude directory with `projects/` (default: $LORE_CLAUDE_HOME or ~/.claude)
        #[arg(long)]
        home: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// HTTP links between repos: which client calls which route, unused endpoints, unmatched calls
    Api {
        /// Only unused endpoints
        #[arg(long)]
        unused: bool,
        /// Only client calls that match no route
        #[arg(long)]
        unmatched: bool,
        /// Every route with its path, query and body parameters and the calls that reach it
        #[arg(long)]
        endpoints: bool,
        #[arg(long)]
        json: bool,
        /// Only this module (and its submodules)
        #[arg(short, long)]
        module: Option<String>,
        /// Add the links to the client modules' `depends_on` (never removes)
        #[arg(long)]
        write: bool,
    },
    /// Check the knowledge base for problems (exit code 1 on errors)
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Claude Code hook handlers (read the hook JSON from stdin)
    Hook {
        #[command(subcommand)]
        cmd: HookCmd,
    },
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Stop hook: ask the agent to log unrecorded changes before finishing
    Stop,
    /// SessionStart hook: give the session a small map of the project
    SessionStart,
    /// UserPromptSubmit hook: a short brief for the modules the prompt matches
    UserPrompt,
    /// PreToolUse hook: a hint for the first edit of a module in the session (never blocks the edit)
    PreToolUse,
    /// SubagentStart hook: the project map and a task brief for a starting subagent
    SubagentStart,
}

#[derive(Subcommand)]
enum RepoCmd {
    /// Add (or update) a repo; `--path` links its checkout on this machine
    Add {
        name: String,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long, value_delimiter = ',')]
        stack: Vec<String>,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Set where a repo is checked out on this machine
    Path {
        name: String,
        path: PathBuf,
    },
    List,
}

#[derive(Subcommand)]
enum ModuleCmd {
    List,
    Show {
        id: String,
    },
    /// Print the doc file path (to edit it directly)
    Path {
        id: String,
    },
    /// Create or update a module doc
    Set {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long, value_delimiter = ',')]
        paths: Option<Vec<String>>,
        #[arg(long, value_delimiter = ',')]
        depends_on: Option<Vec<String>>,
        #[arg(long, value_delimiter = ',')]
        tags: Option<Vec<String>>,
        /// Replace the markdown body with this file's content
        #[arg(long)]
        body_file: Option<PathBuf>,
    },
}

#[derive(Args)]
struct LogArgs {
    #[arg(short, long)]
    title: String,
    /// fix | feature | refactor | decision | incident | note
    #[arg(short, long, default_value = "fix")]
    kind: String,
    /// Affected module ids (comma-separated)
    #[arg(short, long, value_delimiter = ',')]
    modules: Vec<String>,
    /// What was asked
    #[arg(long, default_value = "")]
    request: String,
    /// Why: root cause / motivation
    #[arg(long, default_value = "")]
    reason: String,
    /// What the agent answered / decided
    #[arg(long, default_value = "")]
    response: String,
    /// What changed and where
    #[arg(long, default_value = "")]
    changes: String,
    #[arg(long, default_value = "")]
    notes: String,
    /// claude-code, codex, human, ...
    #[arg(long, env = "LORE_AGENT")]
    agent: Option<String>,
    /// Who made the change (default: git user.name of the context repo)
    #[arg(long)]
    author: Option<String>,
    /// When it happened, for backfilling: RFC 3339 or git's `2026-10-29 14:03:00 +0500`
    #[arg(long, value_parser = parse_date)]
    date: Option<chrono::DateTime<chrono::Utc>>,
    #[arg(long, value_delimiter = ',')]
    commits: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    tags: Vec<String>,
    /// Use this file as the full markdown body
    #[arg(long)]
    body_file: Option<PathBuf>,
    /// Read the full markdown body from stdin
    #[arg(long)]
    stdin: bool,
}

fn parse_date(s: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    chrono::DateTime::parse_from_rfc3339(s)
        .or_else(|_| chrono::DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z"))
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|e| format!("cannot parse date `{s}`: {e}"))
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let project = cli.project.as_deref();
    match cli.cmd {
        Cmd::Init { dir, name, description } => init(&dir, name, &description),
        Cmd::Clone { url, dir } => clone(&url, dir),
        Cmd::Projects => {
            let reg = Registry::load()?;
            if reg.projects.is_empty() {
                println!("no projects registered — `lore init` or `lore clone <url>`");
            }
            for p in reg.projects {
                println!("{:<20} {}", p.name, p.root.display());
            }
            Ok(())
        }
        Cmd::Root => {
            println!("{}", context::resolve_root(project)?.display());
            Ok(())
        }
        Cmd::Repo { cmd } => repo(project, cmd),
        Cmd::Scan { repo, dry_run } => scan_cmd(project, repo, dry_run),
        Cmd::Module { cmd } => module(project, cmd),
        Cmd::Log(args) => log(project, args),
        Cmd::Changes { module, limit } => {
            let ws = context::open(project)?;
            let entries = match module {
                Some(m) => ws.entries_for(&m)?,
                None => ws.entries()?,
            };
            for e in entries.iter().take(limit) {
                println!(
                    "{}  {:<9} {}  [{}]  {}",
                    e.meta.date.format("%Y-%m-%d %H:%M"),
                    e.meta.kind,
                    e.meta.title,
                    e.meta.modules.join(", "),
                    e.file
                );
            }
            Ok(())
        }
        Cmd::Brief { module, recent, task, files, budget } => {
            let ws = context::open(project)?;
            if task.is_none() && files.is_empty() && budget.is_none() {
                print!("{}", brief::render(&ws, &BriefOptions { focus: module, recent })?);
            } else {
                let files = files.iter().map(|f| focus::resolve_input(f)).collect();
                print!("{}", focus::render(&ws, &FocusOptions { task, files, modules: module, budget })?);
            }
            Ok(())
        }
        Cmd::Which { files } => {
            let ws = context::open(project)?;
            let modules = ws.modules()?;
            let map = focus::PathMap::new(&ws, &modules);
            for f in files {
                match map.owner(&focus::resolve_input(&f)) {
                    Some(o) => println!(
                        "{}  →  {}  ({}; matched `{}`)",
                        f.display(),
                        o.module.meta.id,
                        o.module.meta.title,
                        o.prefix
                    ),
                    None => println!("{}  →  no module", f.display()),
                }
            }
            Ok(())
        }
        Cmd::Search { query } => {
            let ws = context::open(project)?;
            let hits = ws.search(&query.join(" "), 30)?;
            if hits.is_empty() {
                println!("no matches");
            }
            for h in hits {
                println!("[{}] {} — {}\n    {}", h.kind, h.id, h.title, h.snippet);
            }
            Ok(())
        }
        Cmd::Graph { json } => {
            let ws = context::open(project)?;
            let g = graph::build(&ws)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&g)?);
            } else {
                for n in &g.nodes {
                    let deps: Vec<&str> =
                        g.edges.iter().filter(|e| e.source == n.id).map(|e| e.target.as_str()).collect();
                    let flag = if n.missing { " (undocumented)" } else { "" };
                    println!(
                        "{}{flag}{}",
                        n.id,
                        if deps.is_empty() { String::new() } else { format!(" → {}", deps.join(", ")) }
                    );
                }
            }
            Ok(())
        }
        Cmd::Serve { port, open, all, sync } => {
            let projects = serve::projects_to_serve(project, all)?;
            tokio::runtime::Runtime::new()?.block_on(serve::run(projects, port, open, sync))
        }
        Cmd::Mcp => mcp::run(cli.project),
        Cmd::Sync { on_log: Some(on_log), local, .. } => {
            let mut ws = context::open(project)?;
            ws.set_sync_on_log(on_log == OnOff::On, local)?;
            let scope = if local { "this machine (.lore/local.toml)" } else { "the project (lore.toml)" };
            println!("sync after `lore log` is {} for {scope}", if on_log == OnOff::On { "on" } else { "off" });
            if ws.sync_on_log() != (on_log == OnOff::On) {
                println!("note: .lore/local.toml on this machine says otherwise and wins here");
            }
            Ok(())
        }
        Cmd::Sync { message, .. } => {
            let ws = context::open(project)?;
            let msg =
                message.unwrap_or_else(|| format!("lore: sync {}", chrono::Local::now().format("%Y-%m-%d %H:%M")));
            git::sync(&ws.root, &msg)
        }
        Cmd::Ingest { repo, since, limit, dry_run } => maint::ingest(project, repo, since, limit, dry_run),
        Cmd::Stale { json } => maint::stale_cmd(project, json),
        Cmd::Impact { staged, base, paths, limit, json } => {
            maint::impact_cmd(project, &impact::Options { staged, base, paths, limit }, json)
        }
        Cmd::Refresh { module, limit } => maint::refresh_cmd(project, module.as_deref(), limit),
        Cmd::Dead { module, json } => maint::dead_cmd(project, module.as_deref(), json),
        Cmd::Risk { cmd } => risk_cmd::run(project, cmd),
        Cmd::Usage { days, home, json } => maint::usage_cmd(project, days, home.as_deref(), json),
        Cmd::Api { unused, unmatched, endpoints, json, module, write } => {
            apicmd::run(project, apicmd::View { unused, unmatched, endpoints }, json, module.as_deref(), write)
        }
        Cmd::Doctor { json } => maint::doctor(project, json),
        Cmd::Hook { cmd } => {
            match cmd {
                HookCmd::Stop => hook::stop(project),
                HookCmd::SessionStart => hook::session_start(project),
                HookCmd::UserPrompt => hook::user_prompt(project),
                HookCmd::PreToolUse => hook::pre_tool_use(project),
                HookCmd::SubagentStart => hook::subagent_start(project),
            }
            Ok(())
        }
        Cmd::Install { claude, codex, hooks, claude_dir } => {
            let both = !claude && !codex && !hooks;
            let claude_dir = install::claude_dir(claude_dir.as_deref())?;
            if hooks {
                let (path, changed) = install::hooks(&claude_dir)?;
                println!(
                    "Claude Code hooks ({}) → {} ({})",
                    install::HOOKS.iter().map(|h| h.event).collect::<Vec<_>>().join(", "),
                    path.display(),
                    if changed { "added" } else { "already present" }
                );
            }
            if claude || both {
                println!("Claude Code skill → {}", install::claude(&claude_dir)?.display());
                println!("  MCP (optional): claude mcp add lore --scope user -- lore mcp");
            }
            if codex || both {
                println!("Codex instructions → {}", install::codex()?.display());
                println!("  MCP (optional): add to ~/.codex/config.toml:\n    [mcp_servers.lore]\n    command = \"lore\"\n    args = [\"mcp\"]");
            }
            Ok(())
        }
    }
}

fn init(dir: &Path, name: Option<String>, description: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let abs = dunce::canonicalize(dir)?;
    let name = name.unwrap_or_else(|| {
        let dir_name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
        dir_name.strip_suffix("-context").unwrap_or(&dir_name).to_string()
    });
    let ws = Workspace::init(&abs, &name, description)?;
    if !git::is_repo(&ws.root) && git::init(&ws.root).is_ok() {
        println!("initialized git repository");
    }
    Registry::register(&name, &ws.root)?;
    println!("created lore project `{name}` in {}", ws.root.display());
    println!("next:\n  lore repo add back --path ../{name}-back\n  lore scan\n  lore serve --open");
    Ok(())
}

fn clone(url: &str, dir: Option<PathBuf>) -> Result<()> {
    let dir = dir.unwrap_or_else(|| {
        let base = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("context");
        PathBuf::from(base.trim_end_matches(".git"))
    });
    git::clone(url, &dir)?;
    let ws = Workspace::open(&dir)?;
    Registry::register(ws.name(), &ws.root)?;
    println!("registered `{}` at {}", ws.name(), ws.root.display());
    for r in &ws.manifest.repos {
        println!("  link checkout: lore -p {} repo path {} <path>", ws.name(), r.name);
    }
    Ok(())
}

fn repo(project: Option<&str>, cmd: RepoCmd) -> Result<()> {
    let mut ws = context::open(project)?;
    match cmd {
        RepoCmd::Add { name, path, mut url, mut stack, description } => {
            if let Some(p) = &path {
                if url.is_none() {
                    url = git::remote_url(p);
                }
                if stack.is_empty() {
                    stack = scan::detect_stack(p);
                }
            }
            ws.add_repo(RepoSpec { name: name.clone(), url, stack, description }, path.as_deref())?;
            println!("repo `{name}` added to `{}`", ws.name());
            if path.is_some() {
                println!("discover modules: lore scan {name}");
            }
        }
        RepoCmd::Path { name, path } => {
            ws.set_repo_path(&name, &path)?;
            println!("{name} → {}", ws.repo_path(&name).unwrap().display());
        }
        RepoCmd::List => {
            for r in &ws.manifest.repos {
                let local = ws
                    .repo_path(&r.name)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(not linked here)".into());
                println!("{:<12} {:<24} {}  {}", r.name, r.stack.join(","), local, r.url.as_deref().unwrap_or(""));
            }
        }
    }
    Ok(())
}

fn scan_cmd(project: Option<&str>, only: Option<String>, dry_run: bool) -> Result<()> {
    let mut ws = context::open(project)?;
    let names: Vec<String> = match only {
        Some(n) => vec![n],
        None => ws.manifest.repos.iter().map(|r| r.name.clone()).collect(),
    };
    let mut created = 0;
    let mut linked = 0;
    for name in names {
        let Some(path) = ws.repo_path(&name) else {
            if ws.repo(&name).is_none() {
                bail!("unknown repo `{name}`");
            }
            println!("{name}: no local path on this machine, skipped (`lore repo path {name} <dir>`)");
            continue;
        };
        let result = scan::scan_repo(&name, &path).with_context(|| format!("scan {}", path.display()))?;
        println!("{name}: {} candidate modules (stack: {})", result.candidates.len(), result.stack.join(", "));
        if result.skipped > 0 {
            println!("  ! {} more folders skipped (limit reached) — add them with `lore module set`", result.skipped);
        }
        if !dry_run && !result.stack.is_empty() && ws.repo(&name).is_some_and(|r| r.stack.is_empty()) {
            ws.add_repo(
                RepoSpec { name: name.clone(), url: None, stack: result.stack.clone(), description: String::new() },
                None,
            )?;
        }
        for c in result.candidates {
            if let Some(existing) = ws.module(&c.id)? {
                // Dependencies found in the code fill a doc that has none yet; a curated list is kept.
                if existing.meta.depends_on.is_empty() && !c.depends_on.is_empty() {
                    println!("  ~ {}  depends on {}", c.id, c.depends_on.join(", "));
                    if !dry_run {
                        let depends_on = Some(c.depends_on);
                        ws.upsert_module(ModulePatch { id: c.id, depends_on, ..Default::default() })?;
                        linked += 1;
                    }
                }
                continue;
            }
            println!("  + {}  ({})", c.id, c.paths.join(", "));
            if dry_run {
                continue;
            }
            ws.upsert_module(ModulePatch {
                id: c.id,
                title: Some(c.title),
                repo: Some(name.clone()),
                paths: Some(c.paths),
                depends_on: Some(c.depends_on),
                ..Default::default()
            })?;
            created += 1;
        }
    }
    if !dry_run {
        println!("created {created} module docs — ask your agent to fill in Purpose / How it works");
        if linked > 0 {
            println!("filled dependencies of {linked} existing module docs from imports");
        }
    }
    Ok(())
}

fn module(project: Option<&str>, cmd: ModuleCmd) -> Result<()> {
    let ws = context::open(project)?;
    match cmd {
        ModuleCmd::List => {
            for m in ws.modules()? {
                println!(
                    "{:<32} {}",
                    m.meta.id,
                    if m.meta.summary.is_empty() { &m.meta.title } else { &m.meta.summary }
                );
            }
        }
        ModuleCmd::Show { id } => {
            let m = ws.module(&id)?.with_context(|| format!("no module `{id}`"))?;
            print!("{}", frontmatter::render(&m.meta, &m.body)?);
            let history = ws.entries_for(&id)?;
            if !history.is_empty() {
                println!("\n## Change history\n");
                for e in history.iter().take(15) {
                    println!("- {} · {} · {} · {}", e.meta.date.format("%Y-%m-%d"), e.meta.kind, e.meta.title, e.file);
                }
            }
        }
        ModuleCmd::Path { id } => {
            let path = match ws.module(&id)? {
                Some(m) => ws.root.join(m.file),
                None => ws.module_file(&lorebard_core::util::normalize_module_id(&id)?),
            };
            println!("{}", path.display());
        }
        ModuleCmd::Set { id, title, repo, summary, paths, depends_on, tags, body_file } => {
            let body = body_file.map(std::fs::read_to_string).transpose()?;
            let (m, created) =
                ws.upsert_module(ModulePatch { id, title, repo, summary, paths, depends_on, tags, body })?;
            println!("{} {} ({})", if created { "created" } else { "updated" }, m.meta.id, m.file);
        }
    }
    Ok(())
}

fn log(project: Option<&str>, a: LogArgs) -> Result<()> {
    let ws = context::open(project)?;
    // Kind is validated (case-insensitively) by `Workspace::add_entry`.
    let body = if a.stdin {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Some(s)
    } else {
        a.body_file.map(std::fs::read_to_string).transpose()?
    };
    let unknown: Vec<&String> = a.modules.iter().filter(|m| ws.module(m).ok().flatten().is_none()).collect();
    let entry = ws.add_entry(NewEntry {
        title: a.title,
        kind: a.kind,
        modules: a.modules.clone(),
        request: a.request,
        reason: a.reason,
        response: a.response,
        changes: a.changes,
        notes: a.notes,
        agent: a.agent,
        author: a.author.or_else(|| context::git_user(&ws.root)),
        commits: a.commits,
        tags: a.tags,
        date: a.date,
        body,
    })?;
    println!("recorded {} ({})", entry.file, entry.meta.id);
    if let Some(report) = git::sync_after_log(&ws, &entry.meta.id) {
        println!("{report}");
    }
    if !unknown.is_empty() {
        println!(
            "note: no docs yet for {} — create with `lore module set <id> --summary ...`",
            unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}
