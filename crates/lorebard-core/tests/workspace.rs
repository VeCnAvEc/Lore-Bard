//! Workspace, graph and brief tests on temp context repos.

use chrono::{TimeZone, Utc};
use lorebard_core::brief::{self, BriefOptions};
use lorebard_core::config::RepoSpec;
use lorebard_core::model::{ModulePatch, NewEntry, NewRisk, RiskFilter, RiskSeverity, RiskStatus};
use lorebard_core::{graph, Workspace};
use std::fs;
use std::path::Path;

fn setup() -> (tempfile::TempDir, Workspace) {
    let tmp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::init(&tmp.path().join("ctx"), "demo", "Demo app").unwrap();
    let back = tmp.path().join("back");
    fs::create_dir_all(&back).unwrap();
    ws.add_repo(
        RepoSpec { name: "back".into(), url: None, stack: vec!["rust".into()], description: String::new() },
        Some(&back),
    )
    .unwrap();
    (tmp, ws)
}

fn new_risk(title: &str, severity: RiskSeverity, modules: &[&str]) -> NewRisk {
    NewRisk {
        id: None,
        title: title.into(),
        severity,
        modules: modules.iter().map(|m| m.to_string()).collect(),
        files: vec![],
        problem: "Гонка при записи".into(),
        symptoms: String::new(),
        fix: String::new(),
        found: None,
        body: None,
    }
}

const RISK_FILE: &str = "---\nid: lost-update\ntitle: Потеря обновления баланса\nseverity: high            # critical | high | medium | low\nstatus: open              # open | fixed | wontfix\nowner: ann\nmodules:\n- back/pay\nfiles:\n- nectra_back/src/pay.ts:109\nfound: 2026-11-02\n---\n\n## Проблема\n\nГонка.\n\n## Как проявляется\n\n## Что сделать\n";

#[test]
fn no_risks_dir_means_no_risks() {
    let (_tmp, ws) = setup();
    assert!(ws.risks().unwrap().is_empty());
    assert!(ws.risk("x").unwrap().is_none());
}

#[test]
fn reads_the_agreed_format_and_resolves_checkout_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::init(&tmp.path().join("ctx"), "demo", "").unwrap();
    // The repo is `back`, its checkout (and the first segment in `files`) is `nectra_back`.
    let checkout = tmp.path().join("nectra_back");
    fs::create_dir_all(&checkout).unwrap();
    let spec = RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() };
    ws.add_repo(spec, Some(&checkout)).unwrap();
    ws.add_repo(RepoSpec { name: "front".into(), url: None, stack: vec![], description: String::new() }, None).unwrap();
    fs::create_dir_all(ws.root.join("risks")).unwrap();
    fs::write(ws.root.join("risks/README.md"), format!("# Риски\n\n```markdown\n{RISK_FILE}```\n")).unwrap();
    fs::write(ws.root.join("risks/lost-update.md"), RISK_FILE).unwrap();
    fs::write(ws.root.join("risks/crlf.md"), RISK_FILE.replace("lost-update", "crlf").replace('\n', "\r\n")).unwrap();

    let risks = ws.risks().unwrap();
    assert_eq!(risks.len(), 2, "README is not a risk");
    let r = ws.risk("lost-update").unwrap().unwrap();
    assert_eq!(r.meta.severity, RiskSeverity::High);
    assert_eq!(r.meta.found.to_string(), "2026-11-02");
    assert!(r.body.starts_with("## Проблема"));
    let loc = &r.locations[0];
    assert_eq!(loc.repo.as_deref(), Some("back"));
    assert_eq!((loc.path.as_str(), loc.line), ("src/pay.ts", Some(109)));
    let abs = loc.abs.as_deref().unwrap();
    assert!(abs.ends_with("/nectra_back/src/pay.ts") && !abs.contains('\\'), "{abs}");

    // Repo name as the first segment; no checkout here, no absolute path.
    fs::write(ws.root.join("risks/f.md"), RISK_FILE.replace("lost-update", "f").replace("nectra_back/", "front/"))
        .unwrap();
    let f = ws.risk("f").unwrap().unwrap();
    assert_eq!(f.locations[0].repo.as_deref(), Some("front"));
    assert!(f.locations[0].abs.is_none());
}

#[test]
fn status_change_keeps_the_file_as_written() {
    let (_tmp, ws) = setup();
    fs::create_dir_all(ws.root.join("risks")).unwrap();
    let path = ws.root.join("risks/lost-update.md");
    fs::write(&path, RISK_FILE).unwrap();
    let r = ws.set_risk_status("lost-update", RiskStatus::Fixed).unwrap();
    assert_eq!(r.meta.status, RiskStatus::Fixed);
    let expected = RISK_FILE.replace("status: open   ", "status: fixed   ");
    assert_eq!(fs::read_to_string(&path).unwrap(), expected, "comments, extra keys and body survive");

    // CRLF files keep their line endings.
    fs::write(&path, RISK_FILE.replace('\n', "\r\n")).unwrap();
    ws.set_risk_status("lost-update", RiskStatus::Wontfix).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("status: wontfix              # open | fixed | wontfix\r\n"), "{text}");
    assert!(ws.set_risk_status("nope", RiskStatus::Fixed).is_err());
}

#[test]
fn add_risk_validates_and_filters_work() {
    let (_tmp, ws) = setup();
    ws.upsert_module(module("back/pay")).unwrap();
    ws.upsert_module(module("back/pay/stripe")).unwrap();
    ws.upsert_module(module("back/auth")).unwrap();

    let mut low = new_risk("Мелочь", RiskSeverity::Low, &["back/auth"]);
    low.found = Some("2026-01-02".parse().unwrap());
    let low = ws.add_risk(low).unwrap();
    assert_eq!(low.meta.id, "мелочь");
    assert_eq!(low.file, "risks/мелочь.md");
    let text = fs::read_to_string(ws.root.join(&low.file)).unwrap();
    assert!(text.contains("found: 2026-01-02\n"), "{text}");
    assert!(text.contains("## Проблема\n\nГонка при записи\n\n## Как проявляется\n\n\n\n## Что сделать\n"), "{text}");

    ws.add_risk(new_risk("Гонка", RiskSeverity::Critical, &["back/pay/stripe"])).unwrap();
    let again = ws.add_risk(new_risk("Гонка", RiskSeverity::High, &["back/pay"])).unwrap();
    assert_eq!(again.meta.id, "гонка-2", "derived ids get a suffix");

    // Unknown module, no module, unsafe and taken ids are refused.
    assert!(ws.add_risk(new_risk("x", RiskSeverity::Low, &["back/ghost"])).is_err());
    assert!(ws.add_risk(new_risk("x", RiskSeverity::Low, &[])).is_err());
    for id in ["../evil", "a/b", ".hidden", "гонка"] {
        let bad = NewRisk { id: Some(id.into()), ..new_risk("x", RiskSeverity::Low, &["back/pay"]) };
        assert!(ws.add_risk(bad).is_err(), "{id}");
    }

    ws.set_risk_status("гонка", RiskStatus::Fixed).unwrap();
    let ids =
        |f: RiskFilter| -> Vec<String> { ws.risks_filtered(&f).unwrap().into_iter().map(|r| r.meta.id).collect() };
    assert_eq!(ids(RiskFilter::default()), ["гонка-2", "мелочь", "гонка"], "open first, then severity");
    let module_filter = RiskFilter { module: Some("back/pay".into()), ..Default::default() };
    assert_eq!(ids(module_filter), ["гонка-2", "гонка"], "includes submodules");
    let open = RiskFilter { status: Some(RiskStatus::Open), severity: Some(RiskSeverity::Low), ..Default::default() };
    assert_eq!(ids(open), ["мелочь"]);
}

#[test]
fn risks_are_searchable_and_listed_in_the_full_brief() {
    let (_tmp, ws) = setup();
    ws.upsert_module(module("back/pay")).unwrap();
    ws.add_risk(new_risk("Потеря обновления баланса", RiskSeverity::High, &["back/pay"])).unwrap();
    let hits = ws.search("баланс", 5).unwrap();
    assert_eq!(hits[0].kind, "risk");

    let full = brief::render(&ws, &BriefOptions::default()).unwrap();
    assert!(full.contains("## Open risks (1)"), "{full}");
    let focused = brief::render(&ws, &BriefOptions { focus: vec!["back/pay".into()], recent: 0 }).unwrap();
    assert!(focused.contains("### Open risks of `back/pay`"), "{focused}");
    assert!(focused.contains("- **high** Потеря обновления баланса"), "{focused}");

    ws.set_risk_status(&ws.risks().unwrap()[0].meta.id, RiskStatus::Fixed).unwrap();
    assert!(!brief::render(&ws, &BriefOptions::default()).unwrap().contains("Open risks"));
}

fn module(id: &str) -> ModulePatch {
    ModulePatch { id: id.into(), ..Default::default() }
}

fn entry(title: &str, modules: &[&str]) -> NewEntry {
    NewEntry {
        title: title.into(),
        kind: "fix".into(),
        modules: modules.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn init_layout_and_reopen() {
    let (_tmp, ws) = setup();
    for f in
        ["lore.toml", ".gitignore", "README.md", "AGENTS.md", "modules/.gitkeep", "log/.gitkeep", "decisions/.gitkeep"]
    {
        assert!(ws.root.join(f).is_file(), "missing {f}");
    }
    assert!(Workspace::init(&ws.root, "again", "").is_err(), "re-init must fail");
    let ws2 = Workspace::open(&ws.root).unwrap();
    assert_eq!(ws2.name(), "demo");
    assert_eq!(ws2.manifest.project.description, "Demo app");
    assert_eq!(ws2.manifest.repos[0].stack, vec!["rust"]);
    assert!(ws2.repo_path("back").unwrap().is_dir());
    assert!(Workspace::open(&ws.root.join("modules")).is_err());
}

#[test]
fn add_repo_validation_and_merge() {
    let (tmp, mut ws) = setup();
    let spec = |name: &str| RepoSpec { name: name.into(), url: None, stack: vec![], description: String::new() };
    assert!(ws.add_repo(spec("a/b"), None).is_err());
    assert!(ws.add_repo(spec(""), None).is_err());
    // update keeps existing fields when new ones are empty
    ws.add_repo(RepoSpec { description: "API".into(), ..spec("Back") }, None).unwrap();
    let r = ws.repo("back").unwrap();
    assert_eq!(r.stack, vec!["rust"]);
    assert_eq!(r.description, "API");
    assert_eq!(ws.manifest.repos.len(), 1);
    assert!(ws.set_repo_path("nope", tmp.path()).is_err());
    assert!(ws.set_repo_path("back", &tmp.path().join("missing")).is_err());
    let sub = tmp.path().join("back").join("src");
    fs::create_dir_all(&sub).unwrap();
    assert_eq!(ws.repo_for_dir(&sub).as_deref(), Some("back"));
    assert_eq!(ws.repo_for_dir(tmp.path()), None);
}

#[test]
fn upsert_module_create_update_merge() {
    let (_tmp, ws) = setup();
    let (m, created) = ws
        .upsert_module(ModulePatch {
            summary: Some("JWT auth".into()),
            depends_on: Some(vec!["back/redis".into(), "Back/DB".into(), "back/redis".into(), " ".into()]),
            tags: Some(vec!["security".into()]),
            ..module("back/auth")
        })
        .unwrap();
    assert!(created);
    assert_eq!(m.file, "modules/back/auth.md");
    assert_eq!(m.meta.title, "auth");
    assert_eq!(m.meta.repo.as_deref(), Some("back"), "repo inferred from id");
    assert_eq!(m.meta.depends_on, vec!["back/db", "back/redis"], "normalized, sorted, deduped");
    assert!(m.body.contains("## Purpose"), "stub body");

    // None fields untouched
    let (m, created) = ws.upsert_module(ModulePatch { title: Some("Auth".into()), ..module("back/auth") }).unwrap();
    assert!(!created);
    assert_eq!(m.meta.title, "Auth");
    assert_eq!(m.meta.summary, "JWT auth");
    assert_eq!(m.meta.depends_on, vec!["back/db", "back/redis"]);
    assert_eq!(m.meta.tags, vec!["security"]);
    assert!(m.body.contains("## Purpose"), "body kept");

    // `""` clears depends_on; body replaced
    let (m, _) = ws
        .upsert_module(ModulePatch {
            depends_on: Some(vec!["".into()]),
            body: Some("# Auth\n\nNew body\n".into()),
            ..module("back/auth")
        })
        .unwrap();
    assert!(m.meta.depends_on.is_empty());
    assert_eq!(m.body, "# Auth\n\nNew body\n");
    assert_eq!(m.meta.summary, "JWT auth");

    assert!(ws.upsert_module(ModulePatch { depends_on: Some(vec!["../x".into()]), ..module("back/auth") }).is_err());
    assert!(ws.upsert_module(module("bad id")).is_err());

    // module without a known repo
    let (m, _) = ws.upsert_module(module("shared/glossary")).unwrap();
    assert_eq!(m.meta.repo, None);
}

#[test]
fn module_lookup_and_invalid_files() {
    let (_tmp, ws) = setup();
    ws.upsert_module(module("back/auth")).unwrap();
    // hand-written file whose frontmatter id differs from its path
    let dir = ws.root.join("modules").join("misc");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("whatever.md"), "---\nid: back/billing\nsummary: Payments\n---\n# Billing\n").unwrap();
    // no frontmatter: id from path, title from heading
    fs::write(dir.join("notes.md"), "# Team notes\n\ntext\n").unwrap();
    // broken yaml: skipped, not fatal
    fs::write(dir.join("broken.md"), "---\nid: [oops\n---\nbody\n").unwrap();
    // non-markdown ignored
    fs::write(dir.join("readme.txt"), "x").unwrap();

    let ids: Vec<String> = ws.modules().unwrap().into_iter().map(|m| m.meta.id).collect();
    assert_eq!(ids, vec!["back/auth", "back/billing", "misc/notes"]);
    let billing = ws.module("BACK/billing").unwrap().unwrap();
    assert_eq!(billing.meta.title, "Billing");
    assert_eq!(billing.meta.repo.as_deref(), Some("back"));
    assert_eq!(billing.file, "modules/misc/whatever.md");
    assert_eq!(ws.module("misc/notes").unwrap().unwrap().meta.title, "Team notes");
    assert!(ws.module("back/nothing").unwrap().is_none());
    assert!(ws.module("..").is_err());

    // updating a module found by frontmatter id writes back to its own file
    let (m, created) =
        ws.upsert_module(ModulePatch { summary: Some("Stripe".into()), ..module("back/billing") }).unwrap();
    assert!(!created);
    assert_eq!(m.file, "modules/misc/whatever.md");
    assert!(!ws.module_file("back/billing").exists());
}

#[test]
fn add_entry_validation_ids_and_body() {
    let (_tmp, ws) = setup();
    assert!(ws.add_entry(entry("  ", &[])).is_err());
    assert!(ws.add_entry(NewEntry { kind: "bugfix".into(), ..entry("x", &[]) }).is_err());
    assert!(ws.add_entry(entry("x", &["bad id"])).is_err());

    let e = ws.add_entry(NewEntry { kind: "".into(), ..entry("Plain note", &[]) }).unwrap();
    assert_eq!(e.meta.kind, "note", "empty kind defaults to note");
    let e = ws.add_entry(NewEntry { kind: " Feature ".into(), ..entry("Cased", &[]) }).unwrap();
    assert_eq!(e.meta.kind, "feature");

    let date = Utc.with_ymd_and_hms(2024, 3, 5, 14, 7, 9).unwrap();
    let new = NewEntry {
        date: Some(date),
        request: "Users loop on login".into(),
        reason: "Cookie path".into(),
        response: "Explained and fixed".into(),
        changes: "auth.rs".into(),
        notes: "  ".into(),
        agent: Some("".into()),
        author: Some("dev".into()),
        ..entry("Fix login redirect loop!", &["Back/Auth"])
    };
    let a = ws.add_entry(new.clone()).unwrap();
    assert_eq!(a.meta.id, "2024-03-05-1407-fix-login-redirect-loop");
    assert_eq!(a.file, "log/2024/03/2024-03-05-1407-fix-login-redirect-loop.md");
    assert_eq!(a.meta.modules, vec!["back/auth"]);
    assert_eq!(a.meta.agent, None, "empty agent dropped");
    assert_eq!(a.meta.author.as_deref(), Some("dev"));
    let sections: Vec<&str> = a.body.lines().filter(|l| l.starts_with('#')).collect();
    assert_eq!(sections, vec!["# Fix login redirect loop!", "## Request", "## Reason", "## Response", "## Changes"]);
    assert!(a.body.contains("Explained and fixed"));

    // id collisions get a numeric suffix
    let b = ws.add_entry(new.clone()).unwrap();
    let c = ws.add_entry(new).unwrap();
    assert_eq!(b.meta.id, format!("{}-2", a.meta.id));
    assert_eq!(c.meta.id, format!("{}-3", a.meta.id));

    // explicit body overrides sections; non-alphanumeric title falls back to `entry`
    let d = ws
        .add_entry(NewEntry { body: Some("\n custom body \n".into()), request: "ignored".into(), ..entry("!!!", &[]) })
        .unwrap();
    assert!(d.meta.id.ends_with("-entry"));
    assert!(d.body.contains("custom body") && !d.body.contains("ignored"));

    // what is written is what is read back
    let loaded = ws.entries().unwrap().into_iter().find(|e| e.meta.id == a.meta.id).unwrap();
    assert_eq!(loaded.meta.date, date);
    assert_eq!(loaded.body, a.body);
}

#[test]
fn entries_order_filter_and_invalid_skipped() {
    let (_tmp, ws) = setup();
    for (day, title, modules) in
        [(1, "old", vec!["back/auth"]), (3, "new", vec!["back/auth/jwt"]), (2, "mid", vec!["back/authz", "front/x"])]
    {
        let date = Utc.with_ymd_and_hms(2025, 1, day, 10, 0, 0).unwrap();
        ws.add_entry(NewEntry { date: Some(date), ..entry(title, &modules) }).unwrap();
    }
    fs::write(ws.root.join("log").join("junk.md"), "no frontmatter here").unwrap();
    fs::write(ws.root.join("log").join("bad.md"), "---\ntitle: missing required fields\n---\n").unwrap();

    let titles = |es: Vec<lorebard_core::model::Entry>| es.into_iter().map(|e| e.meta.title).collect::<Vec<_>>();
    assert_eq!(titles(ws.entries().unwrap()), vec!["new", "mid", "old"]);
    assert_eq!(titles(ws.entries_for("back/auth").unwrap()), vec!["new", "old"], "prefix match is per segment");
    assert_eq!(titles(ws.entries_for("back").unwrap()), vec!["new", "mid", "old"]);
    assert!(ws.entries_for("nothing").unwrap().is_empty());
}

#[test]
fn search_modules_and_entries() {
    let (_tmp, ws) = setup();
    ws.upsert_module(ModulePatch { summary: Some("JWT tokens and sessions".into()), ..module("back/auth") }).unwrap();
    ws.add_entry(NewEntry { reason: "jwt expired too early".into(), ..entry("Token refresh", &["back/auth"]) })
        .unwrap();
    let hits = ws.search("JWT", 10).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].kind, "module", "modules get a bonus");
    assert!(hits.iter().any(|h| h.kind == "entry" && h.snippet.contains("jwt expired")));
    // BM25 ranks by any matching term: an unknown extra word doesn't hide the hits, unknown words alone find nothing.
    assert_eq!(ws.search("jwt nonexistentword", 10).unwrap().len(), 2);
    assert!(ws.search("qqqzzz nonexistentword", 10).unwrap().is_empty());
    assert!(ws.search("   ", 10).unwrap().is_empty());
    assert_eq!(ws.search("jwt", 1).unwrap().len(), 1);
}

#[test]
fn graph_missing_nodes_counts_last_change() {
    let (_tmp, ws) = setup();
    ws.upsert_module(ModulePatch {
        depends_on: Some(vec!["back/db".into(), "ext/stripe".into()]),
        ..module("back/auth")
    })
    .unwrap();
    ws.upsert_module(ModulePatch { depends_on: Some(vec!["back/db".into()]), ..module("back/billing") }).unwrap();
    let d1 = Utc.with_ymd_and_hms(2025, 5, 1, 0, 0, 0).unwrap();
    let d2 = Utc.with_ymd_and_hms(2025, 6, 1, 0, 0, 0).unwrap();
    ws.add_entry(NewEntry { date: Some(d2), ..entry("b", &["back/auth", "back/db"]) }).unwrap();
    ws.add_entry(NewEntry { date: Some(d1), ..entry("a", &["back/auth"]) }).unwrap();

    let g = graph::build(&ws).unwrap();
    let node = |id: &str| g.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no node {id}"));
    assert_eq!(g.nodes.len(), 4);
    assert_eq!(g.edges.len(), 3);
    let auth = node("back/auth");
    assert!(!auth.missing);
    assert_eq!(auth.entries, 2);
    assert_eq!(auth.last_change, Some(d2));
    let db = node("back/db");
    assert!(db.missing);
    assert_eq!(db.title, "db");
    assert_eq!(db.repo.as_deref(), Some("back"));
    assert_eq!(db.entries, 1);
    let stripe = node("ext/stripe");
    assert!(stripe.missing);
    assert_eq!(stripe.repo, None, "unknown repo prefix");
    let billing = node("back/billing");
    assert_eq!((billing.entries, billing.last_change), (0, None));
    let json = serde_json::to_value(&g).unwrap();
    assert!(json["nodes"].is_array() && json["edges"][0]["source"].is_string());
}

#[test]
fn brief_focus_history_and_unknown() {
    let (_tmp, ws) = setup();
    ws.upsert_module(ModulePatch {
        title: Some("Auth".into()),
        summary: Some("JWT".into()),
        depends_on: Some(vec!["back/db".into()]),
        paths: Some(vec!["src/auth".into()]),
        body: Some("# Auth\n\n## Purpose\n\nLogs users in.\n".into()),
        ..module("back/auth")
    })
    .unwrap();
    ws.upsert_module(ModulePatch { depends_on: Some(vec!["back/auth".into()]), ..module("back/api") }).unwrap();
    ws.add_entry(NewEntry { request: "fix loop".into(), reason: "cookie".into(), ..entry("Fix loop", &["back/auth"]) })
        .unwrap();
    ws.add_entry(entry("Unrelated", &["back/api"])).unwrap();

    let plain = brief::render(&ws, &BriefOptions::default()).unwrap();
    assert!(plain.starts_with("# demo — project context"));
    assert!(plain.contains("Demo app"));
    assert!(plain.contains("- **back**") && plain.contains("stack: rust") && plain.contains("local: `"));
    assert!(plain.contains("## Modules (2)"));
    assert!(plain.contains("`back/auth` **Auth** — JWT → back/db"));
    assert!(plain.contains("## Recent changes (2 total)"));
    assert!(!plain.contains("## Focus"));
    assert!(plain.contains("## Recording your work"));

    let focused =
        brief::render(&ws, &BriefOptions { focus: vec!["back/auth".into(), "back/ghost".into()], recent: 1 }).unwrap();
    assert!(focused.contains("## Focus: `back/auth` — Auth"));
    assert!(focused.contains("File: `modules/back/auth.md` · code: src/auth"));
    assert!(focused.contains("Depends on: back/db"));
    assert!(focused.contains("Used by: back/api"));
    assert!(focused.contains("## Purpose\n\nLogs users in."));
    assert!(!focused.contains("# Auth\n"), "module h1 stripped");
    assert!(focused.contains("### History of `back/auth`"));
    assert!(focused.contains("##### Request") && focused.contains("##### Reason"), "entry headings demoted");
    assert!(!focused.contains("\n## Request"));
    assert!(!focused.contains("# Fix loop\n"), "entry h1 stripped");
    assert!(focused.contains("## Focus: `back/ghost`\n\n_No such module documented yet._"));
    let recent = focused.split("## Recent changes").nth(1).unwrap();
    assert_eq!(recent.lines().filter(|l| l.starts_with("- ")).count(), 1, "recent limit");
}

#[test]
fn empty_workspace_brief_and_graph() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(Path::new(&tmp.path().join("ctx")), "empty", "").unwrap();
    let b = brief::render(&ws, &BriefOptions::default()).unwrap();
    assert!(b.contains("_No repos linked yet"));
    assert!(b.contains("_Nothing recorded yet._"));
    let g = graph::build(&ws).unwrap();
    assert!(g.nodes.is_empty() && g.edges.is_empty());
}
