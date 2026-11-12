//! Focused briefs: just the context an agent needs for one task or a set of files,
//! trimmed to a token budget. Also maps file paths to the modules that own them.

use crate::brief::{entry_line, strip_h1};
use crate::model::{Entry, Module, Risk, RiskSeverity};
use crate::search::{DocKind, Index};
use crate::util::normalize_module_id;
use crate::Workspace;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const DEFAULT_BUDGET: usize = 4000;
const MAX_TASK_MODULES: usize = 4;
const MAX_NEIGHBOURS: usize = 6;
const MAX_ENTRIES: usize = 8;
const MAX_RISKS: usize = 12;
const RISK_SECTION: &str = "Open risks in these modules";
/// Shared plumbing modules: pulled in as neighbours only when the query hits them directly.
const BASE_MODULES: &[&str] = &["common", "config", "database", "lib", "queues", "app", "api-client", "ui"];

#[derive(Default)]
pub struct FocusOptions {
    /// Free-text task description to search for.
    pub task: Option<String>,
    /// Files the agent is about to touch (absolute, or relative to the context of `resolve_input`).
    pub files: Vec<PathBuf>,
    /// Module ids to include explicitly.
    pub modules: Vec<String>,
    /// Token budget; `None` = [`DEFAULT_BUDGET`], `Some(0)` = unlimited.
    pub budget: Option<usize>,
}

/// Rough token count for mixed ru/en markdown.
pub fn estimate_tokens(s: &str) -> usize {
    (s.chars().count() as f64 / 3.5).ceil() as usize
}

fn is_base(id: &str) -> bool {
    id.rsplit('/').next().is_some_and(|n| BASE_MODULES.contains(&n))
}

// ---- path -> module ------------------------------------------------------

fn norm(s: &str) -> String {
    let s = s.replace('\\', "/");
    let s = s.trim_start_matches("./").trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

fn within(path: &str, prefix: &str) -> bool {
    !prefix.is_empty() && (path == prefix || path.strip_prefix(prefix).is_some_and(|r| r.starts_with('/')))
}

/// Absolute path for an existing file (relative to cwd), otherwise the input as given.
pub fn resolve_input(p: &Path) -> PathBuf {
    let abs =
        if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().map(|d| d.join(p)).unwrap_or_default() };
    if abs.exists() {
        dunce::canonicalize(&abs).unwrap_or(abs)
    } else if p.is_absolute() {
        abs
    } else {
        p.to_path_buf()
    }
}

pub struct Owner<'a> {
    pub module: &'a Module,
    /// The module path that matched.
    pub prefix: String,
}

/// Maps paths to owning modules. Module `paths` are taken relative to the module repo's
/// local checkout or one of its two parent dirs (monorepos keep `back/src/...` style paths).
pub struct PathMap<'a> {
    /// (normalized prefix, is absolute, module path as written, module)
    prefixes: Vec<(String, bool, String, &'a Module)>,
}

impl<'a> PathMap<'a> {
    pub fn new(ws: &Workspace, modules: &'a [Module]) -> Self {
        let all: Vec<PathBuf> = ws.manifest.repos.iter().filter_map(|r| ws.repo_path(&r.name)).collect();
        let mut prefixes = vec![];
        for m in modules {
            let roots = match m.meta.repo.as_deref().and_then(|r| ws.repo_path(r)) {
                Some(p) => vec![p],
                None => all.clone(),
            };
            let mut bases: Vec<String> =
                roots.iter().flat_map(|r| r.ancestors().take(3)).map(|a| norm(&a.to_string_lossy())).collect();
            bases.sort();
            bases.dedup();
            for p in &m.meta.paths {
                let rel = norm(p);
                if rel.is_empty() {
                    continue;
                }
                for b in &bases {
                    prefixes.push((format!("{b}/{rel}"), true, p.clone(), m));
                }
                prefixes.push((rel, false, p.clone(), m));
            }
        }
        Self { prefixes }
    }

    /// The module owning `path` (longest matching prefix wins). Relative paths are matched
    /// against module paths as written.
    pub fn owner(&self, path: &Path) -> Option<Owner<'a>> {
        self.owner_as_written(path).or_else(|| {
            // A file in a linked git worktree belongs to the module of its twin in the main checkout.
            let (dir, name) = (path.parent().filter(|_| path.is_absolute())?, path.file_name()?);
            let wt = crate::gitlog::Worktree::of(if path.is_dir() { path } else { dir })?;
            let twin = if path.is_dir() { wt.dir_in_main() } else { wt.dir_in_main().join(name) };
            self.owner_as_written(&twin)
        })
    }

    fn owner_as_written(&self, path: &Path) -> Option<Owner<'a>> {
        let p = norm(&path.to_string_lossy());
        let abs = path.is_absolute();
        self.prefixes
            .iter()
            .filter(|(pre, is_abs, _, _)| *is_abs == abs && within(&p, pre))
            .max_by_key(|(pre, ..)| pre.len())
            .map(|(_, _, raw, m)| Owner { module: m, prefix: raw.clone() })
    }
}

// ---- focused brief -------------------------------------------------------

enum State {
    Full,
    Short,
    Dropped,
}

struct Unit {
    section: &'static str,
    full: String,
    short: String,
    state: State,
    /// (priority, target) trim steps; lower priority is trimmed first. Empty = essential.
    steps: Vec<(i32, bool)>,
}

impl Unit {
    fn essential(section: &'static str, text: String) -> Self {
        Self { section, full: text, short: String::new(), state: State::Full, steps: vec![] }
    }
    /// Can be shortened at `prio` and dropped at `prio + 50`.
    fn trimmable(section: &'static str, full: String, short: String, prio: i32) -> Self {
        Self { section, full, short, state: State::Full, steps: vec![(prio, false), (prio + 50, true)] }
    }
    fn text(&self) -> &str {
        match self.state {
            State::Full => &self.full,
            State::Short => &self.short,
            State::Dropped => "",
        }
    }
}

fn assemble(units: &[Unit]) -> String {
    let mut out = String::new();
    let mut section = "";
    for u in units {
        let t = u.text();
        if t.is_empty() {
            continue;
        }
        if u.section != section {
            section = u.section;
            if !section.is_empty() {
                out += &format!("\n## {section}\n\n");
            }
        }
        out += t;
    }
    out
}

/// Applies trim steps in priority order until the rendered text fits `budget` tokens, then
/// restores what still fits (a late big cut may have freed room for earlier small ones).
fn fit(units: &mut [Unit], budget: usize) {
    let mut steps: Vec<(i32, usize, bool)> =
        units.iter().enumerate().flat_map(|(i, u)| u.steps.iter().map(move |&(p, drop)| (p, i, drop))).collect();
    steps.sort();
    let mut applied: Vec<(usize, State)> = vec![];
    for (_, i, drop) in steps {
        if estimate_tokens(&assemble(units)) <= budget {
            break;
        }
        let u = &mut units[i];
        let next = if drop || u.short.is_empty() { State::Dropped } else { State::Short };
        applied.push((i, std::mem::replace(&mut u.state, next)));
    }
    for (i, prev) in applied.into_iter().rev() {
        let cur = std::mem::replace(&mut units[i].state, prev);
        if estimate_tokens(&assemble(units)) > budget {
            units[i].state = cur;
        }
    }
}

fn module_short(m: &Module) -> String {
    let mut s = format!("- `{}` **{}**", m.meta.id, m.meta.title);
    if !m.meta.summary.is_empty() {
        s += &format!(" — {}", m.meta.summary);
    }
    s + "\n"
}

fn module_full(m: &Module, modules: &[Module]) -> String {
    let mut out = format!("### `{}` — {}\n\n", m.meta.id, m.meta.title);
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
    let body = format!("\n{}", strip_h1(&m.body)).replace("\n## ", "\n#### ");
    out + &format!("{}\n\n", body.trim_end())
}

fn entry_full(e: &Entry) -> String {
    let mut out = format!("### {} · {} · {}\n\n", e.meta.date.format("%Y-%m-%d"), e.meta.kind, e.meta.title);
    if !e.meta.modules.is_empty() {
        out += &format!("Modules: {} · ", e.meta.modules.join(", "));
    }
    out += &format!("`{}`\n", e.meta.id);
    let body = format!("\n{}", strip_h1(&e.body)).replace("\n## ", "\n#### ");
    out + &format!("{}\n\n", body.trim_end())
}

fn risk_footer(hidden: usize) -> String {
    let mut s = String::from("\n");
    if hidden > 0 {
        s += &format!("{hidden} more: `lore risk list --status open`. ");
    }
    s + "Details: `lore risk show <id>`; once fixed: `lore risk set <id> --status fixed`.\n"
}

/// A module that a task description points at.
#[derive(Debug, Clone)]
pub struct TaskModule {
    /// Index into the modules slice.
    pub idx: usize,
    pub score: f32,
    /// Distinct task terms found in the module's doc or in one log entry about it (the larger).
    pub matched: usize,
    /// The task names the module: a task term is a word of its id or title.
    pub named: bool,
}

/// What a task description matched: the modules `lore tell --for` focuses on, best first.
#[derive(Debug, Default)]
pub struct TaskMatch {
    /// Distinct terms in the task.
    pub terms: usize,
    pub modules: Vec<TaskModule>,
    /// Modules whose own doc matched well (base modules count only when they are here).
    direct: HashSet<usize>,
    scores: HashMap<usize, f32>,
    /// (entry index, score), best first.
    entries: Vec<(usize, f32)>,
}

impl TaskMatch {
    /// Entries relevant to the task, best first.
    pub fn entries(&self) -> &[(usize, f32)] {
        &self.entries
    }
}

/// Task-to-modules matching shared by `lore tell --for`, `lore_brief` and the prompt hook:
/// module docs score directly, entries lend score to the modules they touch.
pub fn match_task(modules: &[Module], entries: &[Entry], task: &str) -> TaskMatch {
    let by_id: HashMap<&str, usize> = modules.iter().enumerate().map(|(i, m)| (m.meta.id.as_str(), i)).collect();
    let ix = Index::build(modules, entries);
    let query = ix.parse(task);
    let mut out = TaskMatch { terms: query.len(), ..Default::default() };
    let mut matched: HashMap<usize, usize> = HashMap::new();
    let hits = ix.search(&query);
    let best_doc = hits.iter().find(|h| h.kind == DocKind::Module).map(|h| h.score).unwrap_or(0.0);
    for hit in hits {
        match hit.kind {
            DocKind::Module => {
                *out.scores.entry(hit.idx).or_default() += hit.score;
                matched.insert(hit.idx, hit.matched);
                // A weak mention does not make a base module relevant.
                if hit.score >= 0.3 * best_doc {
                    out.direct.insert(hit.idx);
                }
            }
            DocKind::Entry => {
                if out.entries.len() < 30 {
                    for m in entries[hit.idx].meta.modules.iter().filter_map(|m| by_id.get(m.as_str())) {
                        let seen = matched.entry(*m).or_default();
                        *seen = (*seen).max(hit.matched);
                    }
                }
                out.entries.push((hit.idx, hit.score));
            }
            DocKind::Risk => {} // this index holds no risks
        }
    }
    for &(e, s) in out.entries.iter().take(30) {
        let mods = &entries[e].meta.modules;
        for m in mods.iter().filter_map(|m| by_id.get(m.as_str())) {
            *out.scores.entry(*m).or_default() += 0.5 * s / (mods.len() as f32).sqrt();
        }
    }
    let mut cands: Vec<(usize, f32)> = out
        .scores
        .iter()
        .filter(|(i, _)| !is_base(&modules[**i].meta.id) || out.direct.contains(i))
        .map(|(i, s)| (*i, *s))
        .collect();
    cands.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let best = cands.first().map(|c| c.1).unwrap_or(0.0);
    let task_terms: HashSet<String> = ix.analyzer().terms(task).into_iter().collect();
    out.modules = cands
        .into_iter()
        .filter(|c| c.1 >= 0.3 * best)
        .take(MAX_TASK_MODULES)
        .map(|(idx, score)| {
            let m = &modules[idx].meta;
            let name = format!("{} {}", m.id.rsplit('/').next().unwrap_or_default(), m.title);
            TaskModule {
                idx,
                score,
                matched: matched.get(&idx).copied().unwrap_or(0),
                named: ix.analyzer().terms(&name).iter().any(|t| task_terms.contains(t)),
            }
        })
        .collect();
    out
}

pub fn render(ws: &Workspace, opts: &FocusOptions) -> Result<String> {
    let modules = ws.modules()?;
    let entries = ws.entries()?;
    let by_id: HashMap<&str, usize> = modules.iter().enumerate().map(|(i, m)| (m.meta.id.as_str(), i)).collect();

    let mut primary: Vec<usize> = vec![];
    let mut direct: HashSet<usize> = HashSet::new();
    fn add_primary(i: usize, primary: &mut Vec<usize>) {
        if !primary.contains(&i) {
            primary.push(i);
        }
    }
    let mut notes: Vec<String> = vec![];
    for id in &opts.modules {
        match normalize_module_id(id).ok().and_then(|id| by_id.get(id.as_str()).copied()) {
            Some(i) => {
                add_primary(i, &mut primary);
                direct.insert(i);
            }
            None => notes.push(format!("no module `{id}`")),
        }
    }
    if !opts.files.is_empty() {
        let map = PathMap::new(ws, &modules);
        for f in &opts.files {
            match map.owner(f) {
                Some(o) => {
                    let i = by_id[o.module.meta.id.as_str()];
                    add_primary(i, &mut primary);
                    direct.insert(i);
                    notes.push(format!("`{}` → `{}`", f.display(), o.module.meta.id));
                }
                None => notes.push(format!("`{}` → no module", f.display())),
            }
        }
    }

    // Task relevance: module docs score directly, entries lend score to the modules they touch.
    let mut mscore: HashMap<usize, f32> = HashMap::new();
    let mut ranked_entries: Vec<(usize, f32)> = vec![];
    if let Some(task) = opts.task.as_deref().filter(|t| !t.trim().is_empty()) {
        let found = match_task(&modules, &entries, task);
        direct.extend(&found.direct);
        for m in &found.modules {
            add_primary(m.idx, &mut primary);
        }
        mscore = found.scores;
        ranked_entries = found.entries;
    }

    // Entries: by task relevance (boosted when touching a focus module), else newest touching the focus.
    let touches = |e: &Entry| e.meta.modules.iter().any(|m| by_id.get(m.as_str()).is_some_and(|i| primary.contains(i)));
    let picked: Vec<usize> = if ranked_entries.is_empty() {
        (0..entries.len()).filter(|&e| touches(&entries[e])).take(MAX_ENTRIES).collect()
    } else {
        let mut r: Vec<(usize, f32)> =
            ranked_entries.iter().map(|&(e, s)| (e, if touches(&entries[e]) { s * 1.3 } else { s })).collect();
        r.sort_by(|a, b| b.1.total_cmp(&a.1));
        r.into_iter().take(MAX_ENTRIES).map(|(e, _)| e).collect()
    };

    // 1-hop neighbours of the focus modules.
    let mut links: HashMap<usize, usize> = HashMap::new();
    for &p in &primary {
        let m = &modules[p];
        let deps = m.meta.depends_on.iter().filter_map(|d| by_id.get(d.as_str()).copied());
        let users = modules.iter().enumerate().filter(|(_, o)| o.meta.depends_on.contains(&m.meta.id)).map(|(i, _)| i);
        for n in deps.chain(users) {
            if !primary.contains(&n) && (!is_base(&modules[n].meta.id) || direct.contains(&n)) {
                *links.entry(n).or_default() += 1;
            }
        }
    }
    let mut neighbours: Vec<usize> = links.keys().copied().collect();
    neighbours.sort_by(|a, b| {
        let key = |i: &usize| (mscore.get(i).copied().unwrap_or(0.0), links[i]);
        let (ka, kb) = (key(a), key(b));
        kb.0.total_cmp(&ka.0).then(kb.1.cmp(&ka.1)).then(modules[*a].meta.id.cmp(&modules[*b].meta.id))
    });
    neighbours.truncate(MAX_NEIGHBOURS);

    // ---- render
    let project = &ws.manifest.project;
    let mut head = format!("# {} — focused context\n\n", project.name);
    if !project.description.is_empty() {
        head += &format!("{}\n\n", project.description);
    }
    if let Some(task) = &opts.task {
        head += &format!("**Task:** {}\n\n", task.trim());
    }
    for n in &notes {
        head += &format!("- {n}\n");
    }
    if !notes.is_empty() {
        head += "\n";
    }
    head += &format!(
        "> Context repo `{}`. Only the modules and changes relevant here are shown; full map: `lore brief`, \
         details: `lore module show <id>`, `lore search <words>`.\n",
        ws.root.display()
    );
    let mut repos = String::new();
    for r in &ws.manifest.repos {
        repos += &format!("- **{}**", r.name);
        if !r.description.is_empty() {
            repos += &format!(" — {}", r.description);
        }
        if let Some(p) = ws.repo_path(&r.name) {
            repos += &format!(" · `{}`", p.display());
        }
        repos += "\n";
    }

    let mut units = vec![Unit::essential("", head), Unit::essential("Repositories", repos)];
    if primary.is_empty() && picked.is_empty() {
        units.push(Unit::essential(
            "Focus modules",
            "_Nothing matched — see the module list below or try other words._\n".into(),
        ));
    }
    // Open risks of the focus: the first thing to read and the last thing to be trimmed.
    let focus_ids: Vec<&str> = primary.iter().map(|&i| modules[i].meta.id.as_str()).collect();
    let open: Vec<Risk> =
        ws.risks()?.into_iter().filter(|r| r.is_open() && focus_ids.iter().any(|id| r.touches(id))).collect();
    let risk_units = units.len()..units.len() + open.len().min(MAX_RISKS);
    for (k, r) in open.iter().take(MAX_RISKS).enumerate() {
        let prio = match r.meta.severity {
            RiskSeverity::Critical | RiskSeverity::High => 1000,
            RiskSeverity::Medium => 130,
            RiskSeverity::Low => 120,
        } - k as i32;
        units.push(Unit { steps: vec![(prio, true)], ..Unit::essential(RISK_SECTION, r.line()) });
    }
    // Reserves room for the real note, which is only known after fitting; it is never longer.
    let risk_note = units.len();
    if !open.is_empty() {
        units.push(Unit::essential(RISK_SECTION, risk_footer(999)));
    }
    for (k, &i) in primary.iter().enumerate() {
        let m = &modules[i];
        units.push(Unit::trimmable("Focus modules", module_full(m, &modules), module_short(m), 100 - 6 * k as i32));
    }
    for (k, &e) in picked.iter().enumerate() {
        let e = &entries[e];
        units.push(Unit::trimmable("Relevant changes", entry_full(e), entry_line(e), 95 - 6 * k as i32));
    }
    for (k, &i) in neighbours.iter().enumerate() {
        let m = &modules[i];
        units.push(Unit::trimmable(
            "Related modules (1 hop)",
            module_full(m, &modules),
            module_short(m),
            40 - k as i32,
        ));
    }
    let shown: HashSet<usize> = primary.iter().chain(&neighbours).copied().collect();
    let mut others: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (_, m) in modules.iter().enumerate().filter(|(i, _)| !shown.contains(i)) {
        others.entry(m.meta.repo.as_deref().unwrap_or("shared")).or_default().push(&m.meta.id);
    }
    if !others.is_empty() {
        let list: String = others.iter().map(|(r, ids)| format!("- {r}: {}\n", ids.join(", "))).collect();
        units.push(Unit { steps: vec![(5, true)], ..Unit::essential("Other modules", list) });
    }
    units.push(Unit::essential(
        "Recording your work",
        "After each completed change: `lore log --kind fix --title \"...\" -m <ids> --request \"...\" --reason \"...\" \
         --changes \"...\"` (MCP: `lore_log_change`).\n"
            .into(),
    ));

    let budget = opts.budget.unwrap_or(DEFAULT_BUDGET);
    if budget > 0 {
        fit(&mut units, budget);
    }
    if !open.is_empty() {
        let shown = units[risk_units].iter().filter(|u| !matches!(u.state, State::Dropped)).count();
        units[risk_note].full = risk_footer(open.len() - shown);
    }
    let mut out = assemble(&units);
    let shortened = units.iter().filter(|u| matches!(u.state, State::Short)).count();
    let dropped = units.iter().filter(|u| matches!(u.state, State::Dropped)).count();
    out += &format!("\n_~{} tokens", estimate_tokens(&out));
    if shortened + dropped > 0 {
        out += &format!(
            " (budget {budget}: {shortened} sections shortened, {dropped} dropped — raise `--budget` for more)"
        );
    }
    out += "._\n";
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModuleMeta;

    fn module(id: &str, repo: &str, paths: &[&str]) -> Module {
        Module {
            meta: ModuleMeta {
                id: id.into(),
                title: id.into(),
                repo: Some(repo.into()),
                paths: paths.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
            body: String::new(),
            file: String::new(),
        }
    }

    #[test]
    fn path_maps_to_longest_prefix() {
        let tmp = std::env::temp_dir().join(format!("lore-focus-test-{}", std::process::id()));
        let mono = tmp.join("mono");
        std::fs::create_dir_all(mono.join("back")).unwrap();
        let mut ws = Workspace::init(&tmp.join("ctx"), "t", "").unwrap();
        ws.add_repo(
            crate::config::RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() },
            Some(&mono.join("back")),
        )
        .unwrap();
        let modules = vec![
            module("back/billing", "back", &["back/src/modules/billing"]),
            module("back/billing-core", "back", &["back/src/modules/billing/core"]),
            module("back/auth", "back", &["src/modules/auth/"]),
        ];
        let map = PathMap::new(&ws, &modules);
        let root = dunce::canonicalize(&mono).unwrap();
        let owner = |p: PathBuf| map.owner(&p).map(|o| o.module.meta.id.clone());
        // monorepo-style path (relative to the parent of the repo checkout)
        assert_eq!(owner(root.join("back/src/modules/billing/billing.service.ts")).as_deref(), Some("back/billing"));
        assert_eq!(owner(root.join("back/src/modules/billing/core/x.ts")).as_deref(), Some("back/billing-core"));
        // repo-relative path
        assert_eq!(owner(root.join("back/src/modules/auth/auth.ts")).as_deref(), Some("back/auth"));
        // prefix must end at a path boundary
        assert_eq!(owner(root.join("back/src/modules/billing2/x.ts")), None);
        // relative input is matched against module paths as written
        assert_eq!(owner(PathBuf::from("back/src/modules/billing/x.ts")).as_deref(), Some("back/billing"));
        assert_eq!(owner(PathBuf::from("elsewhere/x.ts")), None);
        std::fs::remove_dir_all(&tmp).ok();
    }

    /// A module with a long doc and `n` open risks of the given severity, plus a fixed one.
    fn risky_ws(name: &str, severities: &[&str]) -> (Workspace, std::path::PathBuf) {
        let tmp = std::env::temp_dir().join(format!("lore-focus-risk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ws = Workspace::init(&tmp.join("ctx"), "t", "").unwrap();
        ws.upsert_module(crate::model::ModulePatch {
            id: "back/pay".into(),
            body: Some("# pay\n\n".to_string() + &"Подробное описание модуля оплаты.\n".repeat(400)),
            ..Default::default()
        })
        .unwrap();
        std::fs::create_dir_all(ws.root.join("risks")).unwrap();
        let write = |id: String, severity: &str, status: &str| {
            let text = format!(
                "---\nid: {id}\ntitle: Риск {id}\nseverity: {severity}\nstatus: {status}\nmodules:\n- back/pay\n\
                 files:\n- back/src/pay.ts:7\nfound: 2026-11-02\n---\n\n## Проблема\n"
            );
            std::fs::write(ws.root.join("risks").join(format!("{id}.md")), text).unwrap();
        };
        for (i, s) in severities.iter().enumerate() {
            write(format!("r{i}-{s}"), s, "open");
        }
        write("closed".into(), "critical", "fixed");
        (ws, tmp)
    }

    fn focus(ws: &Workspace, budget: Option<usize>) -> String {
        render(ws, &FocusOptions { modules: vec!["back/pay".into()], budget, ..Default::default() }).unwrap()
    }

    #[test]
    fn open_risks_lead_the_brief_most_severe_first() {
        let (ws, tmp) = risky_ws("order", &["low", "critical", "medium", "high"]);
        let out = focus(&ws, Some(0));
        let pos = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s} missing:\n{out}"));
        assert!(pos("r1-critical") < pos("r3-high"));
        assert!(pos("r3-high") < pos("r2-medium"));
        assert!(pos("r2-medium") < pos("r0-low"));
        assert!(pos("r0-low") < pos("## Focus modules"));
        assert!(!out.contains("`closed`"), "fixed risks stay out");
        assert!(!out.contains(" more: `lore risk list"));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn risks_survive_trimming_and_stay_inside_the_budget() {
        let (ws, tmp) = risky_ws("budget", &["high", "low", "medium"]);
        for budget in [4000, 1500, 400] {
            let out = focus(&ws, Some(budget));
            let body = out.rsplit_once("\n_~").unwrap().0;
            assert!(estimate_tokens(body) <= budget, "{budget}: {} tokens", estimate_tokens(body));
            assert!(out.contains("r0-high"), "{budget}:\n{out}");
        }
        // Room for one line (the head's size depends on the temp path) keeps the most severe and says so.
        let bare = focus(&ws, Some(1));
        assert!(bare.contains("3 more: `lore risk list --status open`"), "{bare}");
        let room = estimate_tokens(bare.rsplit_once("\n_~").unwrap().0) + 25;
        let out = focus(&ws, Some(room));
        assert!(out.contains("r0-high"), "{out}");
        assert!(!out.contains("r1-low") && !out.contains("r2-medium"), "{out}");
        assert!(out.contains("2 more: `lore risk list --status open`"), "{out}");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn long_risk_lists_are_capped() {
        let (ws, tmp) = risky_ws("cap", &["high"; 15]);
        let out = focus(&ws, Some(0));
        assert_eq!(out.matches("- **high**").count(), MAX_RISKS);
        assert!(out.contains("3 more: `lore risk list --status open`"), "{out}");
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn fit_trims_low_priority_first() {
        let mut units = vec![
            Unit::essential("", "head\n".into()),
            Unit::trimmable("A", "x".repeat(700), "short-a\n".into(), 100),
            Unit::trimmable("B", "y".repeat(700), "short-b\n".into(), 40),
        ];
        fit(&mut units, 250);
        assert!(matches!(units[1].state, State::Full));
        assert!(matches!(units[2].state, State::Short));
        fit(&mut units, 8);
        assert!(matches!(units[2].state, State::Dropped));
        assert!(assemble(&units).starts_with("head"));
    }
}
