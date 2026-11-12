//! Does lore pay off? Token use of Claude Code sessions with and without it, read from the local
//! transcripts (`~/.claude/projects/<dir>/**/*.jsonl`).
//!
//! Only counters leave the parser: token usage, tool names, whether a command was a `lore` call and
//! the *length* of lore's tool results. Commands, prompts and outputs are looked at and dropped, so
//! nothing from a conversation can reach the report. The module never writes and never connects
//! anywhere.
//!
//! The comparison is observational: nobody assigned sessions to the groups. The report says so and
//! withholds percentages below [`MIN_SAMPLE`] sessions per group.

use crate::stats::{week_start, weeks_between};
use crate::Workspace;
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// Sessions per group below which a percentage is noise: per-session token use spans orders of
/// magnitude, so a handful of long sessions decides any smaller comparison.
pub const MIN_SAMPLE: usize = 20;
/// Overrides `~/.claude`, like `--home`.
pub const HOME_ENV: &str = "LORE_CLAUDE_HOME";
/// Rough size of a token in characters, for lore's tool results (their usage is not itemised).
const CHARS_PER_TOKEN: u64 = 4;

/// Billing weights relative to fresh input: the 5-minute and 1-hour cache writes and the cache read.
const WEIGHT_WRITE_5M: f64 = 1.25;
const WEIGHT_WRITE_1H: f64 = 2.0;
const WEIGHT_READ: f64 = 0.1;

/// `lore <word>` only counts when the word is a command, so prose that happens to start a line with
/// "lore" (a commit message, a heredoc) does not mark a session.
const CLI_COMMANDS: &[&str] = &[
    "init", "clone", "projects", "root", "repo", "scan", "module", "log", "changes", "brief", "which", "search",
    "graph", "serve", "mcp", "sync", "install", "ingest", "stale", "dead", "doctor", "hook", "usage", "risk", "api",
    "impact", "refresh", "tell",
];

#[derive(Debug, Default, Serialize)]
pub struct UsageReport {
    pub project: String,
    pub days: Option<u32>,
    pub min_sample: usize,
    /// Transcript files read, and lines in them that were not valid JSON.
    pub files_read: usize,
    pub bad_lines: usize,
    /// Directories a session may start in to count as this project's.
    pub checkouts: Vec<String>,
    /// Sessions as a whole, their subagents rolled in.
    pub sessions: Cohort,
    /// Every transcript file on its own: a subagent is a shorter, more uniform unit of work.
    pub threads: Cohort,
    pub overhead: Overhead,
    /// Do agents ask lore before they edit; see [`Discipline`].
    pub discipline: Discipline,
    pub caveats: Vec<String>,
}

/// How agents use lore, counted over the same sessions as the rest of the report.
#[derive(Debug, Default, Serialize)]
pub struct Discipline {
    pub sessions: usize,
    /// Sessions with any lore call.
    pub with_lore: usize,
    /// Sessions that edited at least one file; the base of `briefed_first`.
    pub edited: usize,
    /// Editing sessions that asked for a brief (`lore tell`, `lore brief`, `lore_brief`) before
    /// their first edit.
    pub briefed_first: usize,
    /// By the week a session started in, without gaps, oldest first.
    pub weeks: Vec<DisciplineWeek>,
    pub caveats: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DisciplineWeek {
    pub week: NaiveDate,
    pub sessions: usize,
    pub with_lore: usize,
    pub edited: usize,
    pub briefed_first: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Cohort {
    pub with_lore: Group,
    pub without_lore: Group,
    /// With lore relative to without, in percent; `None` when the sample is too small.
    pub comparison: Option<Comparison>,
    /// Why there is no comparison.
    pub refused: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Group {
    pub sessions: usize,
    pub median_tokens: f64,
    pub mean_tokens: f64,
    pub median_weighted_input: f64,
    pub mean_weighted_input: f64,
    pub median_output: f64,
    pub mean_tool_calls: f64,
    pub mean_grep: f64,
    pub mean_glob: f64,
    pub mean_read: f64,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub median_tokens_pct: f64,
    pub median_weighted_input_pct: f64,
    pub mean_search_calls_pct: f64,
}

#[derive(Debug, Default, Serialize)]
pub struct Overhead {
    pub lore_calls: u64,
    pub result_chars: u64,
    /// `result_chars` / 4. Each result also stays in the context for the rest of the session and is
    /// re-read from cache on every later turn, so this is the floor of the cost.
    pub result_tokens_est: u64,
    pub tokens_per_session_est: f64,
    /// Those tokens against the fresh input and cache writes of sessions with lore.
    pub share_of_new_input_pct: Option<f64>,
}

/// `~/.claude`, or the override.
pub fn claude_home(over: Option<&Path>) -> Result<PathBuf> {
    if let Some(dir) = over {
        return Ok(dir.to_path_buf());
    }
    if let Some(dir) = std::env::var_os(HOME_ENV).filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::home_dir().context("cannot determine home directory")?.join(".claude"))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tool {
    Grep,
    Glob,
    Read,
    Lore,
    Other,
}

#[derive(Debug, Clone, Copy, Default)]
struct Tokens {
    total: u64,
    output: u64,
    fresh: u64,
    weighted: f64,
}

impl Tokens {
    fn from_usage(u: &Value) -> Self {
        let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
        let (input, output, read, write) =
            (n("input_tokens"), n("output_tokens"), n("cache_read_input_tokens"), n("cache_creation_input_tokens"));
        let hour =
            u.pointer("/cache_creation/ephemeral_1h_input_tokens").and_then(Value::as_u64).unwrap_or(0).min(write);
        Self {
            total: input + output + read + write,
            output,
            fresh: input + write,
            weighted: input as f64
                + (write - hour) as f64 * WEIGHT_WRITE_5M
                + hour as f64 * WEIGHT_WRITE_1H
                + read as f64 * WEIGHT_READ,
        }
    }
}

/// What one transcript contributes. Keyed by message and tool-call id, because the same message is
/// written once per content block and resumed sessions repeat earlier records.
#[derive(Debug, Default)]
struct Tally {
    usage: HashMap<String, Tokens>,
    tools: HashMap<String, Tool>,
    /// Length of the result of each lore call.
    results: HashMap<String, u64>,
    first: Option<DateTime<Utc>>,
    last: Option<DateTime<Utc>>,
    /// When a brief was first asked for, and when a file was first edited.
    first_brief: Option<DateTime<Utc>>,
    first_edit: Option<DateTime<Utc>>,
}

/// The earlier of two moments, `None` only when both are.
fn earlier(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

impl Tally {
    fn absorb(&mut self, other: &Tally) {
        self.usage.extend(other.usage.iter().map(|(k, v)| (k.clone(), *v)));
        self.tools.extend(other.tools.iter().map(|(k, v)| (k.clone(), *v)));
        self.results.extend(other.results.iter().map(|(k, v)| (k.clone(), *v)));
        self.last = self.last.max(other.last);
        self.first = earlier(self.first, other.first);
        self.first_brief = earlier(self.first_brief, other.first_brief);
        self.first_edit = earlier(self.first_edit, other.first_edit);
    }

    /// A brief asked for strictly before the first edit: in the same turn its answer came too late.
    fn briefed_first(&self) -> bool {
        matches!((self.first_brief, self.first_edit), (Some(b), Some(e)) if b < e)
    }

    fn uses_lore(&self) -> bool {
        self.tools.values().any(|t| *t == Tool::Lore)
    }

    fn count(&self, tool: Tool) -> usize {
        self.tools.values().filter(|t| **t == tool).count()
    }
}

struct Thread {
    session: String,
    cwd: Option<String>,
    dir: String,
    subagent: bool,
    tally: Tally,
}

#[derive(Deserialize)]
struct Record {
    cwd: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    timestamp: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    usage: Option<Value>,
    content: Option<Value>,
}

/// Is this tool call a use of lore: a `lore_*` MCP tool, the lore skill or the CLI through a shell?
fn classify(name: &str, input: &Value) -> Tool {
    match name {
        "Grep" => Tool::Grep,
        "Glob" => Tool::Glob,
        "Read" => Tool::Read,
        "Bash" | "PowerShell" if input.get("command").and_then(Value::as_str).is_some_and(calls_lore) => Tool::Lore,
        "Skill"
            if input
                .get("skill")
                .and_then(Value::as_str)
                .is_some_and(|s| s == "lore" || s.starts_with("lore:") || s.ends_with(":lore")) =>
        {
            Tool::Lore
        }
        _ if name.starts_with("mcp__") && name.rsplit("__").next().is_some_and(|t| t.starts_with("lore_")) => {
            Tool::Lore
        }
        _ => Tool::Other,
    }
}

/// Does any step of a shell command run the `lore` binary?
fn calls_lore(command: &str) -> bool {
    !lore_commands(command).is_empty()
}

/// The lore subcommand of every step of a shell command that runs the `lore` binary; `""` when the
/// step only shows flags.
fn lore_commands(command: &str) -> Vec<&str> {
    let mut steps = vec![command];
    for sep in ["\n", "&&", "||", ";", "|"] {
        steps = steps.iter().flat_map(|s| s.split(sep)).collect();
    }
    steps
        .iter()
        .filter_map(|step| {
            let mut words = step
                .split_whitespace()
                .map(|w| w.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | '{' | '}')))
                .filter(|w| !w.is_empty() && *w != "&")
                .skip_while(|w| w.contains('=') || matches!(*w, "sudo" | "env" | "command" | "time" | "timeout"));
            let program = words.next()?;
            let base = program.rsplit(['/', '\\']).next().unwrap_or(program);
            if !base.strip_suffix(".exe").unwrap_or(base).eq_ignore_ascii_case("lore") {
                return None;
            }
            match words.next()? {
                // `lore -p demo brief`: the command comes after the global flags.
                flag if flag.starts_with('-') => Some(words.find(|w| CLI_COMMANDS.contains(w)).unwrap_or("")),
                word => CLI_COMMANDS.contains(&word).then_some(word),
            }
        })
        .collect()
}

/// Does this tool call ask lore for a brief of the task: `lore tell`, `lore brief` or `lore_brief`?
fn asks_brief(name: &str, input: &Value) -> bool {
    match name {
        "Bash" | "PowerShell" => input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|c| lore_commands(c).iter().any(|w| matches!(*w, "tell" | "brief"))),
        _ => name.starts_with("mcp__") && name.rsplit("__").next() == Some("lore_brief"),
    }
}

/// Tools that change a file.
fn edits_file(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit")
}

fn result_chars(content: &Value) -> u64 {
    match content {
        Value::String(s) => s.chars().count() as u64,
        Value::Array(blocks) => {
            blocks.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).map(|t| t.chars().count() as u64).sum()
        }
        _ => 0,
    }
}

fn read_transcript(path: &Path, dir: &str, bad_lines: &mut usize) -> Result<Thread> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let subagent = stem.starts_with("agent-") || path.components().any(|c| c.as_os_str() == "subagents");
    let mut thread =
        Thread { session: stem.clone(), cwd: None, dir: dir.to_string(), subagent, tally: Tally::default() };
    let mut named = false;
    let mut anonymous = 0usize;
    // The time of the record being read; one without a timestamp keeps the previous one.
    let mut now: Option<DateTime<Utc>> = None;
    for line in std::io::BufReader::new(std::fs::File::open(path)?).split(b'\n') {
        let line = line?;
        // Most of the volume is records with no usage and no tool calls; don't parse those.
        let text = String::from_utf8_lossy(&line);
        if !text.contains("\"assistant\"") && !text.contains("\"tool_result\"") {
            continue;
        }
        let record: Record = match serde_json::from_slice(&line) {
            Ok(r) => r,
            Err(_) => {
                *bad_lines += 1;
                continue;
            }
        };
        if !named {
            if let Some(id) = record.session_id {
                thread.session = id;
                named = true;
            }
        }
        if thread.cwd.is_none() {
            thread.cwd = record.cwd;
        }
        if let Some(at) = record.timestamp.and_then(|t| DateTime::parse_from_rfc3339(&t).ok()) {
            now = Some(at.with_timezone(&Utc));
            thread.tally.last = thread.tally.last.max(now);
            thread.tally.first = earlier(thread.tally.first, now);
        }
        let Some(message) = record.message else { continue };
        if let Some(usage) = &message.usage {
            let key = message.id.clone().unwrap_or_else(|| {
                anonymous += 1;
                format!("{stem}#{anonymous}")
            });
            thread.tally.usage.insert(key, Tokens::from_usage(usage));
        }
        for block in message.content.as_ref().and_then(Value::as_array).into_iter().flatten() {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    let input = block.get("input").unwrap_or(&Value::Null);
                    let tool = classify(name, input);
                    if edits_file(name) {
                        thread.tally.first_edit = earlier(thread.tally.first_edit, now);
                    } else if asks_brief(name, input) {
                        thread.tally.first_brief = earlier(thread.tally.first_brief, now);
                    }
                    let id = block.get("id").and_then(Value::as_str).map(String::from).unwrap_or_else(|| {
                        anonymous += 1;
                        format!("{stem}#{anonymous}")
                    });
                    thread.tally.tools.insert(id, tool);
                }
                Some("tool_result") => {
                    let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else { continue };
                    if thread.tally.tools.get(id) == Some(&Tool::Lore) {
                        let size = block.get("content").map(result_chars).unwrap_or(0);
                        thread.tally.results.insert(id.to_string(), size);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(thread)
}

/// Lower-cased (Windows paths differ in drive-letter case between sessions), `/`-separated.
fn norm(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.trim_end_matches('/');
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        p.to_string()
    }
}

/// `C:\Users\me` → `c--users-me`: how a cwd is spelled as a directory under `projects/`.
fn encode_dir(normed: &str) -> String {
    // Claude Code keeps ASCII letters and digits only: `Рабочий стол` becomes twelve dashes.
    normed.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().to_lowercase()
}

fn is_inside(cwd: &str, checkout: &str) -> bool {
    cwd == checkout || cwd.strip_prefix(checkout).is_some_and(|rest| rest.starts_with('/'))
}

/// The context repo, the linked repos, the git checkouts they live in and those checkouts' worktrees.
fn checkouts(ws: &Workspace) -> Vec<String> {
    let mut roots: Vec<PathBuf> = vec![ws.root.clone()];
    roots.extend(ws.manifest.repos.iter().filter_map(|r| ws.repo_path(&r.name)));
    let mut out = Vec::new();
    for root in roots {
        let root = dunce::canonicalize(&root).unwrap_or(root);
        out.push(norm(&root.to_string_lossy()));
        let Some(top) = root.ancestors().find(|d| d.join(".git").exists()) else { continue };
        out.push(norm(&top.to_string_lossy()));
        let Ok(linked) = std::fs::read_dir(top.join(".git").join("worktrees")) else { continue };
        for wt in linked.flatten() {
            if let Ok(gitdir) = std::fs::read_to_string(wt.path().join("gitdir")) {
                out.push(norm(gitdir.trim().trim_end_matches(".git")));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

fn group(tallies: &[&Tally]) -> Group {
    if tallies.is_empty() {
        return Group::default();
    }
    let n = tallies.len() as f64;
    let sum = |f: &dyn Fn(&Tally) -> f64| tallies.iter().map(|t| f(t)).sum::<f64>();
    let all = |f: &dyn Fn(&Tally) -> f64| tallies.iter().map(|t| f(t)).collect::<Vec<f64>>();
    let tokens = |t: &Tally| t.usage.values().map(|u| u.total as f64).sum::<f64>();
    let weighted = |t: &Tally| t.usage.values().map(|u| u.weighted).sum::<f64>();
    let output = |t: &Tally| t.usage.values().map(|u| u.output as f64).sum::<f64>();
    Group {
        sessions: tallies.len(),
        median_tokens: median(&mut all(&tokens)),
        mean_tokens: sum(&tokens) / n,
        median_weighted_input: median(&mut all(&weighted)),
        mean_weighted_input: sum(&weighted) / n,
        median_output: median(&mut all(&output)),
        mean_tool_calls: sum(&|t| t.tools.len() as f64) / n,
        mean_grep: sum(&|t| t.count(Tool::Grep) as f64) / n,
        mean_glob: sum(&|t| t.count(Tool::Glob) as f64) / n,
        mean_read: sum(&|t| t.count(Tool::Read) as f64) / n,
    }
}

fn cohort(tallies: &[&Tally]) -> Cohort {
    let (with, without): (Vec<&Tally>, Vec<&Tally>) = tallies.iter().copied().partition(|t| t.uses_lore());
    let (with_lore, without_lore) = (group(&with), group(&without));
    let pct = |a: f64, b: f64| if b > 0.0 { (a - b) / b * 100.0 } else { 0.0 };
    let search = |g: &Group| g.mean_grep + g.mean_glob + g.mean_read;
    let enough = with_lore.sessions >= MIN_SAMPLE && without_lore.sessions >= MIN_SAMPLE;
    Cohort {
        comparison: enough.then(|| Comparison {
            median_tokens_pct: pct(with_lore.median_tokens, without_lore.median_tokens),
            median_weighted_input_pct: pct(with_lore.median_weighted_input, without_lore.median_weighted_input),
            mean_search_calls_pct: pct(search(&with_lore), search(&without_lore)),
        }),
        refused: (!enough).then(|| {
            format!(
                "процент не считаю: нужно хотя бы {MIN_SAMPLE} в каждой группе, а есть {} с lore и {} без",
                with_lore.sessions, without_lore.sessions
            )
        }),
        with_lore,
        without_lore,
    }
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "jsonl"))
        .map(|e| e.into_path())
        .collect()
}

/// Builds the report from the transcripts under `<home>/projects`.
pub fn report(ws: &Workspace, home: &Path, days: Option<u32>, now: DateTime<Utc>) -> Result<UsageReport> {
    let checkouts = checkouts(ws);
    // Linked repos side by side in one folder are often worked on from that folder.
    let parents: Vec<String> = ws
        .manifest
        .repos
        .iter()
        .filter_map(|r| ws.repo_path(&r.name))
        .filter_map(|p| dunce::canonicalize(&p).unwrap_or(p).parent().map(|d| norm(&d.to_string_lossy())))
        .collect();
    let encoded: Vec<String> = checkouts.iter().chain(&parents).map(|c| encode_dir(c)).collect();
    let mut out = UsageReport {
        project: ws.name().to_string(),
        days,
        min_sample: MIN_SAMPLE,
        checkouts: checkouts.clone(),
        ..Default::default()
    };

    let mut threads = Vec::new();
    for dir in std::fs::read_dir(home.join("projects")).into_iter().flatten().flatten() {
        let name = dir.file_name().to_string_lossy().to_lowercase();
        // The cwd decides below; the name just spares reading other projects' gigabytes.
        if !dir.path().is_dir() || !encoded.iter().any(|e| name == *e || name.starts_with(&format!("{e}-"))) {
            continue;
        }
        for file in jsonl_files(&dir.path()) {
            out.files_read += 1;
            threads.push(read_transcript(&file, &name, &mut out.bad_lines)?);
        }
    }

    // A session belongs to the project by where it started: its own transcript's cwd, or a
    // subagent's, or at worst the directory it is filed under.
    let mut started: HashMap<&str, (u8, &str)> = HashMap::new();
    for t in &threads {
        let (rank, place) = match &t.cwd {
            Some(cwd) if !t.subagent => (0, cwd.as_str()),
            Some(cwd) => (1, cwd.as_str()),
            None => (2, t.dir.as_str()),
        };
        let slot = started.entry(&t.session).or_insert((rank, place));
        if rank < slot.0 {
            *slot = (rank, place);
        }
    }
    let selected = |session: &str| {
        started.get(session).is_some_and(|(rank, place)| {
            let cwd = norm(place);
            if *rank < 2 {
                checkouts.iter().any(|c| is_inside(&cwd, c)) || parents.contains(&cwd)
            } else {
                encoded.contains(&cwd)
            }
        })
    };
    let cutoff = days.map(|d| now - Duration::days(d as i64));

    let mut sessions: HashMap<&str, Tally> = HashMap::new();
    for t in threads.iter().filter(|t| selected(&t.session)) {
        sessions.entry(&t.session).or_default().absorb(&t.tally);
    }
    let fresh = |tally: &Tally| !tally.usage.is_empty() && cutoff.is_none_or(|c| tally.last.is_some_and(|l| l >= c));
    let kept: Vec<&Tally> = sessions.values().filter(|t| fresh(t)).collect();
    let kept_threads: Vec<&Tally> = threads
        .iter()
        .filter(|t| selected(&t.session) && sessions.get(t.session.as_str()).is_some_and(fresh))
        .map(|t| &t.tally)
        .filter(|t| !t.usage.is_empty())
        .collect();
    out.sessions = cohort(&kept);
    out.threads = cohort(&kept_threads);

    let with: Vec<&&Tally> = kept.iter().filter(|t| t.uses_lore()).collect();
    let chars: u64 = with.iter().flat_map(|t| t.results.values()).sum();
    let tokens = chars / CHARS_PER_TOKEN;
    let new_input: u64 = with.iter().flat_map(|t| t.usage.values()).map(|u| u.fresh).sum();
    out.overhead = Overhead {
        lore_calls: with.iter().map(|t| t.count(Tool::Lore) as u64).sum(),
        result_chars: chars,
        result_tokens_est: tokens,
        tokens_per_session_est: if with.is_empty() { 0.0 } else { tokens as f64 / with.len() as f64 },
        share_of_new_input_pct: (new_input > 0).then(|| tokens as f64 / new_input as f64 * 100.0),
    };

    out.discipline = discipline(&kept, now);

    out.caveats = vec![
        "Группы не рандомизированы: lore вызывали в других задачах, не в тех же самых. Разница между группами — наблюдение, а не эффект lore.".into(),
        "Токены на сессию сильно зависят от длины и сложности задачи; сравнивать стоит медианы, среднее тянут единичные длинные сессии.".into(),
        "Сессия помечена «с lore», если хоть один её вызов пошёл в lore, даже в конце. Запись в лог после работы её туда тоже относит.".into(),
        "Контекст, попавший через CLAUDE.md, hook или вручную вставленный brief, здесь не виден: такая сессия считается «без lore».".into(),
        format!("Взвешенный ввод = input + {WEIGHT_WRITE_5M}×запись в кэш (5 мин) + {WEIGHT_WRITE_1H}×запись (1 ч) + {WEIGHT_READ}×чтение из кэша. Токены lore — оценка: символы / {CHARS_PER_TOKEN}, без повторных чтений из кэша на следующих ходах."),
    ];
    Ok(out)
}

fn discipline(sessions: &[&Tally], now: DateTime<Utc>) -> Discipline {
    let mut out = Discipline {
        caveats: vec![
            "Brief считается запрошенным, если агент сам вызвал `lore tell`, `lore brief` или MCP-инструмент `lore_brief` раньше первой правки файла (Edit, Write, MultiEdit, NotebookEdit). Вызов в том же ходу, что и правка, не засчитывается.".into(),
            "Контекст, подложенный hook-ом, CLAUDE.md или вставленный вручную, в транскрипте вызовом не выглядит: такая сессия здесь считается «без brief».".into(),
            "Правки через shell (sed, git apply) правкой не считаются; сессии без правок файлов в долю «brief до правки» не входят.".into(),
        ],
        ..Default::default()
    };
    let mut weeks: HashMap<NaiveDate, DisciplineWeek> = HashMap::new();
    for t in sessions {
        let (lore, edited, briefed) = (t.uses_lore(), t.first_edit.is_some(), t.briefed_first());
        out.sessions += 1;
        out.with_lore += usize::from(lore);
        out.edited += usize::from(edited);
        out.briefed_first += usize::from(briefed);
        let Some(week) = t.first.map(week_start) else { continue };
        let w = weeks.entry(week).or_insert(DisciplineWeek {
            week,
            sessions: 0,
            with_lore: 0,
            edited: 0,
            briefed_first: 0,
        });
        w.sessions += 1;
        w.with_lore += usize::from(lore);
        w.edited += usize::from(edited);
        w.briefed_first += usize::from(briefed);
    }
    if let Some(first) = sessions.iter().filter_map(|t| t.first).min() {
        out.weeks = weeks_between(first, now)
            .into_iter()
            .map(|week| {
                weeks.remove(&week).unwrap_or(DisciplineWeek {
                    week,
                    sessions: 0,
                    with_lore: 0,
                    edited: 0,
                    briefed_first: 0,
                })
            })
            .collect();
    }
    out
}

fn thousands(n: f64) -> String {
    match n.abs() {
        v if v >= 1e6 => format!("{:.2}M", n / 1e6),
        v if v >= 1e3 => format!("{:.1}k", n / 1e3),
        _ => format!("{n:.0}"),
    }
}

fn render_cohort(out: &mut String, title: &str, c: &Cohort) {
    use std::fmt::Write;
    let (a, b) = (&c.with_lore, &c.without_lore);
    let _ = writeln!(out, "{title}\n{:<28}{:>14}{:>14}", "", "с lore", "без lore");
    let mut row = |label: &str, x: String, y: String| {
        let _ = writeln!(out, "{label:<28}{x:>14}{y:>14}");
    };
    row("n", a.sessions.to_string(), b.sessions.to_string());
    let t = |v: f64| thousands(v);
    let d = |v: f64| format!("{v:.1}");
    row("токены, медиана", t(a.median_tokens), t(b.median_tokens));
    row("токены, среднее", t(a.mean_tokens), t(b.mean_tokens));
    row("взвеш. ввод, медиана", t(a.median_weighted_input), t(b.median_weighted_input));
    row("взвеш. ввод, среднее", t(a.mean_weighted_input), t(b.mean_weighted_input));
    row("вывод, медиана", t(a.median_output), t(b.median_output));
    row("вызовов инструментов", d(a.mean_tool_calls), d(b.mean_tool_calls));
    row("Grep", d(a.mean_grep), d(b.mean_grep));
    row("Glob", d(a.mean_glob), d(b.mean_glob));
    row("Read", d(a.mean_read), d(b.mean_read));
    match (&c.comparison, &c.refused) {
        (Some(p), _) => {
            let _ = writeln!(
                out,
                "с lore к без lore: токены {:+.0}%, взвеш. ввод {:+.0}%, Grep+Glob+Read {:+.0}%",
                p.median_tokens_pct, p.median_weighted_input_pct, p.mean_search_calls_pct
            );
        }
        (None, Some(why)) => {
            let _ = writeln!(out, "{why}");
        }
        _ => {}
    }
    out.push('\n');
}

/// The report as text, for `lore usage`.
pub fn render(r: &UsageReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let span = r.days.map(|d| format!("за {d} дн.")).unwrap_or_else(|| "за всё время".into());
    let _ = writeln!(out, "{}: {span}, файлов прочитано: {}\n", r.project, r.files_read);
    render_cohort(&mut out, "Сессии целиком (с субагентами)", &r.sessions);
    render_cohort(&mut out, "Отдельные агенты (каждый файл — единица)", &r.threads);
    let o = &r.overhead;
    let _ = writeln!(
        out,
        "Расход самого lore: вызовов {}, в результатах ≈{} токенов (≈{} на сессию с lore{})\n",
        o.lore_calls,
        thousands(o.result_tokens_est as f64),
        thousands(o.tokens_per_session_est),
        o.share_of_new_input_pct.map(|p| format!(", {p:.2}% нового ввода этих сессий")).unwrap_or_default()
    );
    let d = &r.discipline;
    let share = |n: usize, of: usize| match of {
        0 => "нет данных".to_string(),
        _ => format!("{n} из {of} ({:.0}%)", n as f64 / of as f64 * 100.0),
    };
    let _ = writeln!(
        out,
        "Дисциплина агента: brief до первой правки — {}; хоть один вызов lore — {}\n",
        share(d.briefed_first, d.edited),
        share(d.with_lore, d.sessions)
    );
    out.push_str("Важно:\n");
    for c in &r.caveats {
        let _ = writeln!(out, "- {c}");
    }
    if r.bad_lines > 0 {
        let _ = writeln!(out, "- Строк с битым JSON пропущено: {}.", r.bad_lines);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn line(v: Value) -> String {
        v.to_string() + "\n"
    }

    /// One assistant turn, written as one record per block the way Claude Code does.
    fn assistant(session: &str, cwd: &str, id: &str, input: u64, tools: &[(&str, &str, Value)]) -> String {
        let usage = json!({"input_tokens": input, "output_tokens": 10, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 100});
        let mut out = line(json!({"type": "assistant", "sessionId": session, "cwd": cwd,
            "timestamp": "2026-10-20T10:00:00Z",
            "message": {"id": id, "usage": usage, "content": [{"type": "thinking", "thinking": "secret thought"}]}}));
        for (tool_id, name, tool_input) in tools {
            out += &line(json!({"type": "assistant", "sessionId": session, "cwd": cwd,
                "timestamp": "2026-10-20T10:00:01Z",
                "message": {"id": id, "usage": usage,
                    "content": [{"type": "tool_use", "id": tool_id, "name": name, "input": tool_input}]}}));
        }
        out
    }

    /// One assistant turn at a given time with one tool call.
    fn turn(session: &str, cwd: &str, at: &str, id: &str, name: &str, input: Value) -> String {
        line(json!({"type": "assistant", "sessionId": session, "cwd": cwd, "timestamp": at,
            "message": {"id": format!("m-{id}"), "usage": {"input_tokens": 1, "output_tokens": 1},
                "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}))
    }

    #[test]
    fn discipline_counts_a_brief_only_before_the_first_edit() {
        let (_tmp, ws, home) = fixture();
        let c = cwd(&ws);
        let edit = json!({"file_path": "a.ts"});
        let bash = |cmd: &str| json!({ "command": cmd });
        // Brief, then edit.
        let good = turn("good", &c, "2026-10-05T10:00:00Z", "g1", "Bash", bash("lore -p demo tell --for task"))
            + &turn("good", &c, "2026-10-05T10:01:00Z", "g2", "Edit", edit.clone());
        write_session(&home, &ws, "good.jsonl", &good);
        // Edit first, the brief comes after; logging at the end still makes it a lore session.
        let late = turn("late", &c, "2026-10-06T10:00:00Z", "l1", "Write", edit.clone())
            + &turn("late", &c, "2026-10-06T10:05:00Z", "l2", "mcp__lore__lore_brief", json!({}))
            + &turn("late", &c, "2026-10-06T10:06:00Z", "l3", "Bash", bash("lore log --kind fix"));
        write_session(&home, &ws, "late.jsonl", &late);
        // The brief was asked by the main thread, the edit made by its subagent afterwards.
        write_session(
            &home,
            &ws,
            "sub.jsonl",
            &turn("sub", &c, "2026-10-14T09:00:00Z", "s1", "mcp__lore__lore_brief", json!({})),
        );
        write_session(
            &home,
            &ws,
            "sub/subagents/agent-1.jsonl",
            &turn("sub", &c, "2026-10-14T09:10:00Z", "s2", "MultiEdit", edit.clone()),
        );
        // Lore without a brief (a search is not one), then an edit.
        let search = turn("search", &c, "2026-10-15T09:00:00Z", "q1", "Bash", bash("lore search fees"))
            + &turn("search", &c, "2026-10-15T09:01:00Z", "q2", "Edit", edit.clone());
        write_session(&home, &ws, "search.jsonl", &search);
        // Brief and edit in one turn: the answer could not be read before editing.
        let same = turn("same", &c, "2026-10-15T12:00:00Z", "x1", "Bash", bash("lore brief"))
            + &turn("same", &c, "2026-10-15T12:00:00Z", "x2", "Edit", edit);
        write_session(&home, &ws, "same.jsonl", &same);
        // No edits at all: outside the base of the share.
        write_session(&home, &ws, "read.jsonl", &turn("read", &c, "2026-10-16T09:00:00Z", "r1", "Read", json!({})));

        let d = report(&ws, &home, None, now()).unwrap().discipline;
        assert_eq!((d.sessions, d.with_lore, d.edited, d.briefed_first), (6, 5, 5, 2));
        let weeks: Vec<(String, usize, usize, usize, usize)> =
            d.weeks.iter().map(|w| (w.week.to_string(), w.sessions, w.with_lore, w.edited, w.briefed_first)).collect();
        assert_eq!(
            weeks,
            vec![
                ("2026-10-05".into(), 2, 2, 2, 1),
                ("2026-10-12".into(), 4, 3, 3, 1),
                ("2026-10-19".into(), 0, 0, 0, 0)
            ]
        );
        assert!(render(&report(&ws, &home, None, now()).unwrap()).contains("brief до первой правки — 2 из 5 (40%)"));
    }

    fn result(session: &str, id: &str, text: &str) -> String {
        line(json!({"type": "user", "sessionId": session,
            "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}}))
    }

    fn fixture() -> (tempfile::TempDir, Workspace, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let ws = Workspace::init(&root.join("ctx"), "demo", "").unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join("projects")).unwrap();
        (tmp, ws, home)
    }

    fn write_session(home: &Path, ws: &Workspace, file: &str, text: &str) {
        let dir = home.join("projects").join(encode_dir(&norm(&ws.root.to_string_lossy()))).join(file);
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(dir, text).unwrap();
    }

    fn cwd(ws: &Workspace) -> String {
        ws.root.to_string_lossy().to_string()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 25, 0, 0, 0).unwrap()
    }

    #[test]
    fn recognises_lore_calls() {
        for c in [
            "lore brief",
            "cd /x && lore log --kind fix",
            "FOO=1 lore search bar",
            "cat x | lore module set a",
            "./target/debug/lore.exe dead --json",
            "& \"C:\\bin\\lore.exe\" stale",
            "lore -p demo brief",
        ] {
            assert!(calls_lore(c), "{c}");
        }
        for c in [
            "cat lore.toml",
            "grep lore src",
            "git commit -m 'lore: sync'",
            "echo lore brief",
            "folklore brief",
            "cargo run -p lorebard-cli",
            "x\nlore is great",
        ] {
            assert!(!calls_lore(c), "{c}");
        }
        assert_eq!(lore_commands("cd x && lore -p demo tell --for 'a; b' | head"), vec!["tell"]);
        assert!(asks_brief("Bash", &json!({"command": "lore brief -m back/fee"})));
        assert!(!asks_brief("Bash", &json!({"command": "lore log --title 'brief'"})));
        assert!(asks_brief("mcp__lore__lore_brief", &Value::Null));
        assert!(!asks_brief("mcp__lore__lore_search", &Value::Null));
        assert_eq!(classify("mcp__lore__lore_brief", &Value::Null), Tool::Lore);
        assert_eq!(classify("Skill", &json!({"skill": "lore"})), Tool::Lore);
        assert_eq!(classify("Skill", &json!({"skill": "folklore-writer"})), Tool::Other);
        assert_eq!(classify("mcp__other__search", &Value::Null), Tool::Other);
    }

    #[test]
    fn weighs_cache_and_splits_the_write_tiers() {
        let t = Tokens::from_usage(&json!({"input_tokens": 100, "output_tokens": 7, "cache_read_input_tokens": 1000,
            "cache_creation_input_tokens": 300, "cache_creation": {"ephemeral_1h_input_tokens": 100}}));
        assert_eq!(t.total, 1407);
        assert_eq!(t.fresh, 400);
        assert!((t.weighted - (100.0 + 200.0 * 1.25 + 100.0 * 2.0 + 100.0)).abs() < 1e-9);
    }

    #[test]
    fn separates_groups_and_rolls_subagents_in() {
        let (_tmp, ws, home) = fixture();
        let c = cwd(&ws);
        // With lore: two messages (the first split over two records must count once) and a lore call.
        let mut s = assistant(
            "s1",
            &c,
            "m1",
            50,
            &[("t1", "Bash", json!({"command": "lore brief"})), ("t2", "Grep", json!({"pattern": "x"}))],
        );
        s += &result("s1", "t1", &"x".repeat(400));
        s += &assistant("s1", &c, "m2", 50, &[("t3", "Read", json!({"file_path": "a"}))]);
        write_session(&home, &ws, "s1.jsonl", &s);
        // Its subagent, in its own file and without a lore call of its own.
        write_session(
            &home,
            &ws,
            "s1/subagents/agent-1.jsonl",
            &assistant("s1", &c, "m3", 50, &[("t4", "Glob", json!({}))]),
        );
        // Without lore.
        write_session(
            &home,
            &ws,
            "s2.jsonl",
            &assistant("s2", &c, "m4", 1, &[("t5", "Bash", json!({"command": "cat lore.toml"}))]),
        );
        // Another checkout: same directory name prefix, different cwd.
        write_session(&home, &ws, "s3.jsonl", &assistant("s3", "/elsewhere", "m5", 1, &[]));

        let r = report(&ws, &home, None, now()).unwrap();
        assert_eq!(r.sessions.with_lore.sessions, 1);
        assert_eq!(r.sessions.without_lore.sessions, 1);
        let g = &r.sessions.with_lore;
        assert_eq!(g.median_tokens, 3.0 * (50.0 + 10.0 + 1000.0 + 100.0));
        assert_eq!(g.mean_tool_calls, 4.0);
        assert_eq!((g.mean_grep, g.mean_glob, g.mean_read), (1.0, 1.0, 1.0));
        assert_eq!(r.threads.with_lore.sessions, 1);
        assert_eq!(r.threads.without_lore.sessions, 2);
        assert_eq!(r.overhead.lore_calls, 1);
        assert_eq!(r.overhead.result_tokens_est, 100);
    }

    #[test]
    fn refuses_a_percentage_below_the_sample_and_gives_one_above() {
        let (_tmp, ws, home) = fixture();
        let c = cwd(&ws);
        let tool = |i: usize| [(format!("t{i}"), "Bash", json!({"command": "lore brief"}))];
        for i in 0..MIN_SAMPLE {
            let t = tool(i);
            let t: Vec<(&str, &str, Value)> = t.iter().map(|(a, b, v)| (a.as_str(), *b, v.clone())).collect();
            write_session(
                &home,
                &ws,
                &format!("w{i}.jsonl"),
                &assistant(&format!("w{i}"), &c, &format!("a{i}"), 100, &t),
            );
        }
        for i in 0..MIN_SAMPLE - 1 {
            write_session(
                &home,
                &ws,
                &format!("n{i}.jsonl"),
                &assistant(&format!("n{i}"), &c, &format!("b{i}"), 100, &[]),
            );
        }
        let r = report(&ws, &home, None, now()).unwrap();
        assert!(r.sessions.comparison.is_none());
        assert!(r.sessions.refused.as_ref().unwrap().contains("процент не считаю"));
        assert!(!render(&r).contains("к без lore"));
        assert!(r.caveats[0].contains("не рандомизированы"));

        let i = MIN_SAMPLE;
        write_session(&home, &ws, &format!("n{i}.jsonl"), &assistant(&format!("n{i}"), &c, &format!("b{i}"), 100, &[]));
        let r = report(&ws, &home, None, now()).unwrap();
        assert!(r.sessions.comparison.is_some());
        assert!(render(&r).contains("с lore к без lore"));
    }

    #[test]
    fn honours_the_day_window_and_never_echoes_content() {
        let (_tmp, ws, home) = fixture();
        let c = cwd(&ws);
        write_session(
            &home,
            &ws,
            "s.jsonl",
            &(assistant("s", &c, "m", 1, &[("t", "Bash", json!({"command": "lore search secret-query"}))])
                + &result("s", "t", "secret-output")),
        );
        let recent = report(&ws, &home, Some(30), now()).unwrap();
        assert_eq!(recent.sessions.with_lore.sessions, 1);
        let text = format!("{}{}", render(&recent), serde_json::to_string(&recent).unwrap());
        assert!(!text.contains("secret"));
        let old = report(&ws, &home, Some(3), now()).unwrap();
        assert_eq!(old.sessions.with_lore.sessions, 0);
    }

    #[test]
    fn missing_home_and_broken_lines_are_not_errors() {
        let (_tmp, ws, home) = fixture();
        assert_eq!(report(&ws, &home.join("nope"), None, now()).unwrap().files_read, 0);
        let good = assistant("s", &cwd(&ws), "m", 1, &[]);
        write_session(&home, &ws, "s.jsonl", &format!("{{\"assistant\": broken\n{good}"));
        let r = report(&ws, &home, None, now()).unwrap();
        assert_eq!(r.bad_lines, 1);
        assert_eq!(r.sessions.without_lore.sessions, 1);
    }

    #[test]
    fn encodes_cwds_like_the_project_directories() {
        assert_eq!(encode_dir(&"C:/Users/LOQ/a_b.c".to_lowercase()), "c--users-loq-a-b-c");
        assert_eq!(encode_dir("/home/me/Рабочий стол/app"), "-home-me--------------app");
        assert!(is_inside("/a/b/c", "/a/b"));
        assert!(!is_inside("/a/bc", "/a/b"));
    }
}
