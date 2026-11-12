//! Context pushed to an agent by hooks, without it asking: a short brief for a user prompt and
//! a hint for the first edit of a module. Both stay small — they are added on every prompt or
//! edit — and say nothing when there is nothing worth saying.

use crate::brief::strip_h1;
use crate::focus::{estimate_tokens, match_task, PathMap, TaskMatch, TaskModule};
use crate::model::{Entry, Module, Risk};
use crate::util::clip;
use crate::Workspace;
use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;

/// Token ceiling of a prompt brief.
pub const PROMPT_BUDGET: usize = 600;
/// Token ceiling of an edit hint.
pub const EDIT_BUDGET: usize = 350;
const MAX_PROMPT_MODULES: usize = 3;
const MAX_PROMPT_CHARS: usize = 1500;
const MIN_TERMS: usize = 2;
const MAX_RISKS: usize = 3;
const MAX_ENTRIES: usize = 2;
const MAX_SUMMARY: usize = 240;

/// What a hook adds to the agent's context.
#[derive(Debug, Default, PartialEq)]
pub struct Pushed {
    /// The context; empty when the modules have nothing to tell yet.
    pub text: String,
    /// Module ids it covers — not to be repeated in the same session.
    pub modules: Vec<String>,
}

/// The module's summary, or the first line of prose in its doc.
fn about(m: &Module) -> String {
    if !m.meta.summary.trim().is_empty() {
        return clip(m.meta.summary.trim(), MAX_SUMMARY);
    }
    strip_h1(&m.body)
        .lines()
        .map(str::trim)
        .find(|l| !(l.is_empty() || l.starts_with('#') || l.starts_with('_') && l.ends_with('_')))
        .map(|l| clip(l, MAX_SUMMARY))
        .unwrap_or_default()
}

/// A few lines about one module: what it is, where its code is, its open risks and `changes`.
/// The flag tells whether there is anything beyond the name.
fn module_block(m: &Module, modules: &[Module], risks: &[Risk], changes: &[&Entry]) -> (String, bool) {
    let about = about(m);
    let mut out = format!("- `{}` **{}**", m.meta.id, clip(&m.meta.title, 60));
    if !about.is_empty() {
        out += &format!(" — {about}");
    }
    out += "\n";
    let mut facts = vec![];
    if !m.meta.paths.is_empty() {
        facts.push(format!("code: {}", clip(&m.meta.paths.join(", "), 120)));
    }
    if !m.meta.depends_on.is_empty() {
        facts.push(format!("depends on: {}", clip(&m.meta.depends_on.join(", "), 120)));
    }
    let used_by: Vec<&str> =
        modules.iter().filter(|o| o.meta.depends_on.contains(&m.meta.id)).map(|o| o.meta.id.as_str()).collect();
    if !used_by.is_empty() {
        facts.push(format!("used by: {}", clip(&used_by.join(", "), 120)));
    }
    if !facts.is_empty() {
        out += &format!("  {}\n", facts.join(" · "));
    }
    let open: Vec<&Risk> = risks.iter().filter(|r| r.is_open() && r.touches(&m.meta.id)).collect();
    for r in open.iter().take(MAX_RISKS) {
        let title = r.meta.title.split_whitespace().collect::<Vec<_>>().join(" ");
        out += &format!("  - open risk **{}** {} · `{}`\n", r.meta.severity.as_str(), clip(&title, 110), r.meta.id);
    }
    if open.len() > MAX_RISKS {
        out += &format!("  - {} more open risks: `lore risk list -m {}`\n", open.len() - MAX_RISKS, m.meta.id);
    }
    for e in changes.iter().take(MAX_ENTRIES) {
        let (date, title) = (e.meta.date.format("%Y-%m-%d"), clip(&e.meta.title, 110));
        out += &format!("  - past change {date} · {} · {title} · `{}`\n", e.meta.kind, e.meta.id);
    }
    (out, !about.is_empty() || !open.is_empty() || !changes.is_empty())
}

/// Whether the task matched this module well enough to interrupt the agent with it.
fn matches_well(m: &TaskModule, terms: usize) -> bool {
    let need = terms.div_ceil(4).clamp(2, 4);
    m.named || m.matched >= need
}

/// Prompts that carry no task: slash commands, harness messages, one-word replies.
fn task_of(prompt: &str) -> Option<String> {
    let p = prompt.trim();
    if p.is_empty() || p.starts_with('/') || p.starts_with('<') {
        return None;
    }
    Some(p.chars().take(MAX_PROMPT_CHARS).collect())
}

/// The modules of a prompt brief: the well-matched ones the session has not seen yet.
pub fn prompt_modules<'a>(found: &'a TaskMatch, modules: &[Module], seen: &HashSet<String>) -> Vec<&'a TaskModule> {
    if found.terms < MIN_TERMS {
        return vec![];
    }
    found
        .modules
        .iter()
        .filter(|m| matches_well(m, found.terms) && !seen.contains(&modules[m.idx].meta.id))
        .take(MAX_PROMPT_MODULES)
        .collect()
}

/// A short brief for a user prompt: the modules it matches (the same matching as `lore tell --for`),
/// their open risks and the past changes closest to the prompt. `None` when the prompt is trivial,
/// nothing matches well or everything matched is in `seen`.
pub fn prompt_brief(ws: &Workspace, prompt: &str, seen: &HashSet<String>) -> Result<Option<Pushed>> {
    let Some(task) = task_of(prompt) else { return Ok(None) };
    let modules = ws.modules()?;
    if modules.is_empty() {
        return Ok(None);
    }
    let entries = ws.entries()?;
    let found = match_task(&modules, &entries, &task);
    let picked = prompt_modules(&found, &modules, seen);
    if picked.is_empty() {
        return Ok(None);
    }
    let risks = ws.risks().unwrap_or_default();
    let head = format!(
        "Lore Bard: project memory of `{}` for this request. Modules it most likely touches:\n",
        clip(&ws.manifest.project.name, 60)
    );
    let foot = "Read the open risks before editing (`lore risk show <id>`). \
                More: `lore tell --for \"<request>\"` (MCP `lore_brief`), `lore module show <id>`.\n";
    let mut out = Pushed { text: head, modules: vec![] };
    for m in picked {
        let module = &modules[m.idx];
        let touching = |e: &&Entry| e.meta.modules.contains(&module.meta.id);
        let mut changes: Vec<&Entry> = found.entries().iter().map(|&(e, _)| &entries[e]).filter(touching).collect();
        if changes.is_empty() {
            changes = entries.iter().filter(touching).collect();
        }
        let (block, _) = module_block(module, &modules, &risks, &changes);
        if !out.modules.is_empty() && estimate_tokens(&out.text) + estimate_tokens(&block) > PROMPT_BUDGET {
            break;
        }
        out.text += &block;
        out.modules.push(module.meta.id.clone());
    }
    out.text = clip(&out.text, PROMPT_BUDGET * 3) + foot;
    Ok(Some(out))
}

/// A hint for the first edit of the module that owns `file` (an absolute path): its summary, open
/// risks and latest changes. `None` when no module owns the file or it is in `seen`; the text is
/// empty when the module is known but has nothing to tell yet.
pub fn edit_hint(ws: &Workspace, file: &Path, seen: &HashSet<String>) -> Result<Option<Pushed>> {
    let modules = ws.modules()?;
    let map = PathMap::new(ws, &modules);
    let Some(owner) = map.owner(file) else { return Ok(None) };
    let module = owner.module;
    if seen.contains(&module.meta.id) {
        return Ok(None);
    }
    let risks = ws.risks().unwrap_or_default();
    let entries = ws.entries_for(&module.meta.id).unwrap_or_default();
    let changes: Vec<&Entry> = entries.iter().collect();
    let (block, useful) = module_block(module, &modules, &risks, &changes);
    let mut out = Pushed { text: String::new(), modules: vec![module.meta.id.clone()] };
    if useful {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.text = format!(
            "Lore Bard: `{}` belongs to module `{}` (first edit of it in this session).\n",
            clip(&name, 80),
            module.meta.id
        );
        out.text += &clip(&block, EDIT_BUDGET * 3);
        out.text += &format!("\nFull doc: `lore module show {}` (MCP `lore_get_module`).\n", module.meta.id);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoSpec;
    use crate::model::{ModulePatch, NewEntry, NewRisk};

    fn project() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("back");
        std::fs::create_dir_all(repo.join("src/billing")).unwrap();
        std::fs::create_dir_all(repo.join("src/auth")).unwrap();
        let mut ws = Workspace::init(&dir.path().join("ctx"), "shop", "").unwrap();
        ws.add_repo(RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() }, None)
            .unwrap();
        ws.set_repo_path("back", &repo).unwrap();
        let module = |id: &str, summary: &str, path: &str, body: Option<&str>| ModulePatch {
            id: id.into(),
            summary: Some(summary.into()),
            paths: Some(vec![path.into()]),
            body: body.map(String::from),
            ..Default::default()
        };
        let billing = "# Billing\n\n## Purpose\n\nInvoices, subscription renewal and payment webhooks from Stripe.\n";
        ws.upsert_module(module("back/billing", "Invoices and Stripe payments", "src/billing", Some(billing))).unwrap();
        ws.upsert_module(module("back/auth", "JWT sessions and login", "src/auth", None)).unwrap();
        ws.upsert_module(module("back/reports", "", "src/reports", None)).unwrap();
        ws.add_entry(NewEntry {
            title: "Retry failed Stripe webhooks".into(),
            kind: "fix".into(),
            modules: vec!["back/billing".into()],
            reason: "Webhook deliveries were dropped on timeout".into(),
            ..Default::default()
        })
        .unwrap();
        ws.add_risk(NewRisk {
            id: None,
            title: "Renewal charges twice on retry".into(),
            severity: crate::model::RiskSeverity::High,
            modules: vec!["back/billing".into()],
            files: vec![],
            problem: String::new(),
            symptoms: String::new(),
            fix: String::new(),
            found: None,
            body: None,
        })
        .unwrap();
        (dir, ws)
    }

    #[test]
    fn prompt_brief_covers_matched_modules_once() {
        let (_dir, ws) = project();
        let none = HashSet::new();
        let b = prompt_brief(&ws, "The Stripe webhook for subscription renewal fails, fix the invoices", &none)
            .unwrap()
            .expect("a brief");
        assert_eq!(b.modules, ["back/billing"]);
        for s in
            ["`back/billing`", "Invoices and Stripe payments", "open risk **high** Renewal", "past change", "Retry"]
        {
            assert!(b.text.contains(s), "missing `{s}` in\n{}", b.text);
        }
        assert!(!b.text.contains("back/auth"), "unrelated module:\n{}", b.text);
        assert!(estimate_tokens(&b.text) <= PROMPT_BUDGET + 60, "{}", estimate_tokens(&b.text));

        // A module the session already got is not repeated.
        let seen: HashSet<String> = b.modules.iter().cloned().collect();
        assert_eq!(prompt_brief(&ws, "The Stripe webhook for subscription renewal fails", &seen).unwrap(), None);
        // The module's name alone is a good match.
        assert_eq!(prompt_brief(&ws, "what is wrong with auth here", &none).unwrap().unwrap().modules, ["back/auth"]);
    }

    #[test]
    fn prompt_brief_is_silent_without_a_good_match() {
        let (_dir, ws) = project();
        let none = HashSet::new();
        for prompt in
            ["", "ok", "да, давай", "/compact", "<task-notification>stripe invoices webhook</task-notification>"]
        {
            assert_eq!(prompt_brief(&ws, prompt, &none).unwrap(), None, "{prompt:?}");
        }
        let unrelated = "Rename the kubernetes deployment manifests and bump the helm chart version";
        assert_eq!(prompt_brief(&ws, unrelated, &none).unwrap(), None);
        // One stray word of a long request is not a match.
        let stray = "Rewrite the kubernetes deployment manifests, helm chart, terraform state, grafana dashboards and \
                     the payments spreadsheet for the quarterly review meeting";
        assert_eq!(prompt_brief(&ws, stray, &none).unwrap(), None);
    }

    #[test]
    fn edit_hint_names_the_owner_and_its_risks() {
        let (dir, ws) = project();
        let none = HashSet::new();
        let file = dir.path().join("back/src/billing/renew.ts");
        let h = edit_hint(&ws, &file, &none).unwrap().expect("an owner");
        assert_eq!(h.modules, ["back/billing"]);
        for s in ["`renew.ts` belongs to module `back/billing`", "open risk **high**", "lore module show back/billing"]
        {
            assert!(h.text.contains(s), "missing `{s}` in\n{}", h.text);
        }
        assert!(estimate_tokens(&h.text) <= EDIT_BUDGET + 80);
        let seen: HashSet<String> = h.modules.into_iter().collect();
        assert_eq!(edit_hint(&ws, &file, &seen).unwrap(), None, "once per module");
        assert_eq!(edit_hint(&ws, &dir.path().join("back/README.md"), &none).unwrap(), None, "no owner");
        // A module with an empty doc is remembered but has nothing to say.
        let stub = edit_hint(&ws, &dir.path().join("back/src/reports/x.ts"), &none).unwrap().unwrap();
        assert_eq!((stub.text.as_str(), stub.modules), ("", vec!["back/reports".to_string()]));
    }
}
