//! End-to-end tests of the `lore` binary against temp dirs (`LORE_HOME` isolates the registry).

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Env {
    tmp: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        Self { tmp: tempfile::tempdir().unwrap() }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.tmp.path().join(rel)
    }

    fn cmd(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lore"));
        c.args(args)
            .current_dir(cwd)
            .env("LORE_HOME", self.path("lore-home"))
            .env_remove("LORE_ROOT")
            .env_remove("LORE_PROJECT")
            .env_remove("LORE_AGENT");
        c
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.cmd(cwd, args).output().unwrap()
    }

    /// Runs in the temp root and asserts success; returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run_in(self.tmp.path(), args);
        assert!(out.status.success(), "lore {args:?} failed:\n{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run_in(self.tmp.path(), args);
        assert!(!out.status.success(), "lore {args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// A context repo `demo` with a Cargo-workspace repo `back` linked and scanned.
    fn project(&self) {
        let back = self.path("demo-back");
        for (rel, content) in [
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/core/Cargo.toml", "[package]\nname = \"core\"\n"),
            ("crates/api/Cargo.toml", "[package]\nname = \"api\"\n[dependencies]\ncore = { path = \"../core\" }\n"),
        ] {
            let p = back.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        let out = self.ok(&["init", "demo-context", "--description", "Demo app"]);
        assert!(out.contains("created lore project `demo`"), "{out}");
        let out = self.ok(&["-p", "demo", "repo", "add", "back", "--path", back.to_str().unwrap()]);
        assert!(out.contains("repo `back` added"), "{out}");
    }
}

#[test]
fn init_repo_scan_module() {
    let env = Env::new();
    env.project();
    assert!(env.path("lore-home/registry.toml").is_file(), "registry written to LORE_HOME");
    assert!(env.ok(&["projects"]).contains("demo"));
    assert!(env.ok(&["-p", "demo", "repo", "list"]).contains("rust"));
    env.fails(&["init", "demo-context"]);

    let dry = env.ok(&["-p", "demo", "scan", "--dry-run"]);
    assert!(dry.contains("+ back/api") && dry.contains("+ back/core"), "{dry}");
    assert!(env.ok(&["-p", "demo", "module", "list"]).trim().is_empty(), "dry run writes nothing");

    let out = env.ok(&["-p", "demo", "scan"]);
    assert!(out.contains("created 2 module docs"), "{out}");
    assert!(env.ok(&["-p", "demo", "scan"]).contains("created 0 module docs"), "scan is idempotent");

    let out = env.ok(&["-p", "demo", "module", "set", "back/api", "--summary", "HTTP API", "--tags", "http,public"]);
    assert!(out.starts_with("updated back/api"), "{out}");
    let out = env.ok(&["-p", "demo", "module", "set", "back/db", "--title", "Database"]);
    assert!(out.starts_with("created back/db"), "{out}");
    let show = env.ok(&["-p", "demo", "module", "show", "back/api"]);
    assert!(show.contains("summary: HTTP API") && show.contains("- back/core") && show.contains("- public"), "{show}");
    env.fails(&["-p", "demo", "module", "show", "back/ghost"]);
    let path = env.ok(&["-p", "demo", "module", "path", "back/new"]);
    assert!(path.trim().ends_with("new.md"));

    // a project path works as well as a registry name
    let ctx = env.path("demo-context");
    assert!(env.ok(&["-p", ctx.to_str().unwrap(), "module", "list"]).contains("back/db"));
    env.fails(&["-p", "nope", "module", "list"]);
}

#[test]
fn log_changes_brief_search_graph() {
    let env = Env::new();
    env.project();
    env.ok(&["-p", "demo", "scan"]);

    let out = env.ok(&[
        "-p",
        "demo",
        "log",
        "--kind",
        "fix",
        "--title",
        "Fix token refresh",
        "-m",
        "back/api,back/ghost",
        "--request",
        "Users get logged out",
        "--reason",
        "Clock skew",
        "--response",
        "Added leeway",
        "--changes",
        "api/src/auth.rs",
        "--date",
        "2024-02-03 04:05:06 +0500",
        "--agent",
        "test",
    ]);
    assert!(out.contains("recorded log/2024/02/2024-02-02-2305-fix-token-refresh.md"), "{out}");
    assert!(out.contains("no docs yet for back/ghost"), "{out}");
    env.ok(&[
        "-p",
        "demo",
        "log",
        "--kind",
        "feature",
        "--title",
        "Add core cache",
        "-m",
        "back/core",
        "--date",
        "2024-03-01T00:00:00Z",
    ]);
    env.fails(&["-p", "demo", "log", "--kind", "bogus", "--title", "x"]);
    env.fails(&["-p", "demo", "log", "--title", "x", "--date", "yesterday"]);

    let file = env.path("demo-context/log/2024/02/2024-02-02-2305-fix-token-refresh.md");
    let text = std::fs::read_to_string(file).unwrap();
    for s in ["agent: test", "## Request", "## Reason", "## Response\n\nAdded leeway", "## Changes"] {
        assert!(text.contains(s), "missing `{s}` in\n{text}");
    }

    let changes = env.ok(&["-p", "demo", "changes"]);
    let lines: Vec<&str> = changes.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("Add core cache") && lines[1].contains("Fix token refresh"), "newest first");
    let only = env.ok(&["-p", "demo", "changes", "-m", "back/api"]);
    assert_eq!(only.lines().count(), 1);
    assert_eq!(env.ok(&["-p", "demo", "changes", "-n", "1"]).lines().count(), 1);

    let brief = env.ok(&["-p", "demo", "brief", "-m", "back/api"]);
    assert!(brief.starts_with("# demo — project context"));
    assert!(brief.contains("## Focus: `back/api`") && brief.contains("##### Response"), "{brief}");
    assert_eq!(env.ok(&["-p", "demo", "tell", "-m", "back/api"]), brief, "`tell` is an alias of `brief`");

    let hits = env.ok(&["-p", "demo", "search", "clock", "skew"]);
    assert!(hits.contains("[entry] 2024-02-02-2305-fix-token-refresh"), "{hits}");
    assert!(env.ok(&["-p", "demo", "search", "zzzz"]).contains("no matches"));

    let g: Value = serde_json::from_str(&env.ok(&["-p", "demo", "graph", "--json"])).unwrap();
    let nodes = g["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    let api = nodes.iter().find(|n| n["id"] == "back/api").unwrap();
    assert_eq!(api["entries"], 1);
    assert_eq!(g["edges"], json!([{"source": "back/api", "target": "back/core"}]));
    assert!(env.ok(&["-p", "demo", "graph"]).contains("back/api → back/core"));
}

#[test]
fn project_resolved_from_cwd() {
    let env = Env::new();
    env.project();
    let deep = env.path("demo-back/crates/api");
    let ctx_mods = env.path("demo-context/modules");
    for cwd in [&deep, &ctx_mods] {
        let out = env.run_in(cwd, &["root"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let root = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
        assert_eq!(dunce::canonicalize(root).unwrap(), dunce::canonicalize(env.path("demo-context")).unwrap());
    }
    // A parent folder holding the linked repos of exactly one project (a monorepo root) resolves to it…
    let out = env.run_in(env.tmp.path(), &["root"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // …an unrelated folder does not.
    let unrelated = env.path("unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();
    let out = env.run_in(&unrelated, &["root"]);
    assert!(!out.status.success(), "no project for an unrelated dir");
}

fn mcp(env: &Env, lines: &[Value]) -> Vec<Value> {
    let mut child = env
        .cmd(env.tmp.path(), &["-p", "demo", "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
        writeln!(stdin, "not json").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn text(resp: &Value) -> &str {
    resp["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn mcp_stdio_server() {
    let env = Env::new();
    env.project();
    env.ok(&["-p", "demo", "scan"]);
    let call = |id: u32, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let resps = mcp(
        &env,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            call(
                3,
                "lore_log_change",
                json!({
                    "title": "Fix MCP thing", "kind": "fix", "modules": ["back/api"],
                    "request": "r", "reason": "why", "response": "said", "changes": "c"
                }),
            ),
            call(4, "lore_upsert_module", json!({"id": "back/api", "summary": "The API"})),
            call(5, "lore_get_module", json!({"id": "back/api"})),
            call(6, "lore_search", json!({"query": "mcp thing"})),
            call(7, "lore_recent_changes", json!({"module": "back/api"})),
            call(8, "lore_brief", json!({"modules": ["back/api"], "recent": 3})),
            call(9, "lore_list_modules", json!({})),
            call(10, "lore_get_module", json!({})),
            call(11, "lore_nope", json!({})),
            json!({"jsonrpc": "2.0", "id": 12, "method": "bogus/method"}),
            json!({"jsonrpc": "2.0", "id": "s", "method": "ping"}),
        ],
    );
    assert_eq!(resps.len(), 14, "one response per request (none for notifications) + parse error");
    let init = &resps[0];
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "lore");

    let tools: Vec<&str> =
        resps[1]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for t in ["lore_brief", "lore_log_change", "lore_upsert_module", "lore_search", "lore_get_module"] {
        assert!(tools.contains(&t), "missing tool {t}");
    }

    assert!(text(&resps[2]).starts_with("Recorded log/"), "{}", resps[2]);
    assert_eq!(text(&resps[3]), "Updated back/api (modules/back/api.md)");
    assert!(text(&resps[4]).contains("summary: The API") && text(&resps[4]).contains("Fix MCP thing"));
    assert!(text(&resps[5]).contains("[entry]"));
    assert!(text(&resps[6]).contains("## Response\n\nsaid"));
    assert!(text(&resps[7]).contains("## Focus: `back/api`"));
    assert!(text(&resps[8]).contains("back/api — api: The API → back/core"), "{}", text(&resps[8]));
    for r in [&resps[9], &resps[10]] {
        assert_eq!(r["result"]["isError"], true);
        assert!(text(r).starts_with("Error: "));
    }
    assert_eq!(resps[11]["error"]["code"], -32601);
    assert_eq!(resps[12]["id"], "s");
    assert_eq!(resps[12]["result"], json!({}));
    assert_eq!(resps.last().unwrap()["error"]["code"], -32700);
}

/// A dated git command: the date decides whether a commit is newer than a module doc.
fn git(dir: &Path, date: &str, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

const LATER: &str = "2099-01-01T00:00:00Z";

/// `demo` with `back/api → back/core` under git, and `front/app → back/api` in a second repo.
fn linked_project(env: &Env) -> PathBuf {
    env.project();
    let back = env.path("demo-back");
    git(&back, "2020-01-01T00:00:00Z", &["init", "-q"]);
    git(&back, "2020-01-01T00:00:00Z", &["add", "."]);
    git(&back, "2020-01-01T00:00:00Z", &["commit", "-qm", "init"]);
    env.ok(&["-p", "demo", "scan"]);
    let front = env.path("demo-front");
    std::fs::create_dir_all(front.join("src")).unwrap();
    env.ok(&["-p", "demo", "repo", "add", "front", "--path", front.to_str().unwrap()]);
    env.ok(&[
        "-p",
        "demo",
        "module",
        "set",
        "front/app",
        "--repo",
        "front",
        "--paths",
        "src",
        "--depends-on",
        "back/api",
    ]);
    back
}

fn stdout(out: Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn impact_of_a_change() {
    let env = Env::new();
    let back = linked_project(&env);
    let lib = back.join("crates/core/src/lib.rs");
    std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
    std::fs::write(&lib, "pub fn a() {}\n").unwrap();
    std::fs::write(back.join("notes.txt"), "x").unwrap();
    env.ok(&[
        "-p",
        "demo",
        "log",
        "--kind",
        "incident",
        "--title",
        "Core fell over",
        "-m",
        "back/core",
        "--reason",
        "Race in the cache",
    ]);
    std::fs::create_dir_all(env.path("demo-context/risks")).unwrap();
    for (name, status, module) in
        [("open", "open", "back/core"), ("gone", "fixed", "back/core"), ("far", "open", "x/y")]
    {
        std::fs::write(
            env.path(&format!("demo-context/risks/{name}.md")),
            format!("---\ntitle: Risk {name}\nseverity: high\nstatus: {status}\nfound: 2026-11-02\nmodules:\n- {module}\n---\n"),
        )
        .unwrap();
    }

    let v: Value = serde_json::from_str(&stdout(env.run_in(&back, &["impact", "--json"]))).unwrap();
    assert_eq!(v["source"], "working tree");
    assert_eq!(v["repo"], "back");
    assert_eq!(v["modules"][0]["id"], "back/core");
    assert_eq!(v["modules"][0]["files"], json!(["crates/core/src/lib.rs"]));
    assert_eq!(v["unowned"], json!(["notes.txt"]));
    let deps: Vec<(&str, u64, &str)> = v["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].as_str().unwrap(), d["distance"].as_u64().unwrap(), d["via"].as_str().unwrap()))
        .collect();
    assert_eq!(deps, vec![("back/api", 1, "back/core"), ("front/app", 2, "back/api")], "crosses repos");
    assert_eq!(v["recent"][0]["reason"], "Race in the cache");
    let risks: Vec<&str> = v["risks"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
    assert_eq!(risks, vec!["Risk open"]);

    let text = stdout(env.run_in(&back, &["impact"]));
    for s in ["## Touched modules", "## Dependents (1 direct, 1 transitive)", "`front/app` (2 hops", "Core fell over"] {
        assert!(text.contains(s), "missing `{s}` in\n{text}");
    }
    let limited: Value = serde_json::from_str(&stdout(env.run_in(&back, &["impact", "-n", "1", "--json"]))).unwrap();
    assert_eq!(limited["dependents"].as_array().unwrap().len(), 1);
    assert_eq!(limited["dependents_total"], 2);

    // Nothing staged yet; then only the staged file counts.
    assert!(stdout(env.run_in(&back, &["impact", "--staged"])).contains("Nothing changed"));
    git(&back, LATER, &["add", "crates/core/src/lib.rs"]);
    let staged: Value = serde_json::from_str(&stdout(env.run_in(&back, &["impact", "--staged", "--json"]))).unwrap();
    assert_eq!(staged["modules"].as_array().unwrap().len(), 1);
    assert_eq!(staged["unowned"], json!([]));

    // A branch against its base, also from a subdirectory; explicit paths need no diff.
    git(&back, LATER, &["branch", "base"]);
    git(&back, LATER, &["commit", "-qm", "core change"]);
    let sub = back.join("crates/api");
    let v: Value = serde_json::from_str(&stdout(env.run_in(&sub, &["impact", "--base", "base", "--json"]))).unwrap();
    assert_eq!(v["source"], "base...HEAD");
    assert_eq!(v["modules"][0]["id"], "back/core");
    assert_eq!(v["stale"][0]["id"], "back/core", "the commit is newer than the doc");
    assert!(!env.run_in(&back, &["impact", "--base", "no-such-ref"]).status.success());
    assert!(!env.run_in(&back, &["impact", "--base", "--output=x"]).status.success());
    let v: Value = serde_json::from_str(&stdout(env.run_in(&back, &["impact", "crates/api", "--json"]))).unwrap();
    assert_eq!(v["modules"][0]["id"], "back/api", "a directory stands for the files in it");

    // Not a git repo: an error, not a panic.
    let plain = env.path("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(!env.run_in(&plain, &["-p", "demo", "impact"]).status.success());
}

#[test]
fn refresh_gives_material_and_writes_nothing() {
    let env = Env::new();
    let back = linked_project(&env);
    assert!(env.ok(&["-p", "demo", "refresh"]).contains("No stale modules"));
    assert!(env.ok(&["-p", "demo", "refresh", "back/core"]).contains("up to date"));
    env.fails(&["-p", "demo", "refresh", "back/ghost"]);

    let lib = back.join("crates/core/src/lib.rs");
    std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
    let big: String = (0..4000).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    std::fs::write(&lib, big).unwrap();
    git(&back, "2021-01-01T00:00:00Z", &["add", "."]);
    git(&back, "2021-01-01T00:00:00Z", &["commit", "-qm", "grow the core"]);
    // Backdate the doc so the 2021 commit is newer, and `module set` can bring it past that.
    let doc = env.path("demo-context/modules/back/core.md");
    let text = std::fs::read_to_string(&doc).unwrap();
    let dated: String =
        text.lines()
            .map(|l| {
                if l.starts_with("updated:") {
                    "updated: 2020-06-01T00:00:00Z\n".to_string()
                } else {
                    format!("{l}\n")
                }
            })
            .collect();
    std::fs::write(&doc, dated).unwrap();
    let before = std::fs::read_to_string(&doc).unwrap();

    let out = env.ok(&["-p", "demo", "refresh"]);
    for s in [
        "## `back/core`",
        "wait",
        "explicitly accepts",
        "grow the core",
        "+pub fn f0()",
        "diff shortened here",
        "### Files",
        "crates/core/src/lib.rs",
    ] {
        assert!(out.contains(s), "missing `{s}` in\n{}", &out[..out.len().min(3000)]);
    }
    assert!(!out.contains("pub fn f3999()"), "the diff is bounded");
    assert!(out.chars().count() < 16_000, "{}", out.chars().count());
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), before, "refresh writes nothing");

    // The path the instructions give for "the doc is still right" clears it.
    env.ok(&["-p", "demo", "module", "set", "back/core"]);
    assert!(env.ok(&["-p", "demo", "refresh", "back/core"]).contains("up to date"));
}

#[test]
fn session_start_hook_output() {
    let env = Env::new();
    let back = linked_project(&env);
    let hook = |input: &str, cwd: &Path| -> Output {
        let mut child = env
            .cmd(cwd, &["hook", "session-start"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };
    let cwd_json = |p: &Path| json!({"cwd": p, "hook_event_name": "SessionStart", "source": "startup"}).to_string();
    let context = |input: &str, cwd: &Path| -> String {
        let v: Value = serde_json::from_str(&stdout(hook(input, cwd))).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        v["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string()
    };
    let unrelated = env.path("unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();

    let text = context(&cwd_json(&back), &unrelated);
    for s in ["Project `demo`", "Repos: back, front", "Current repo: `back`", "lore tell --for", "must record it"] {
        assert!(text.contains(s), "missing `{s}` in\n{text}");
    }
    assert!(!text.contains("critical"), "no risks, no section");

    // Silent success on anything unusable.
    for input in [cwd_json(&unrelated).as_str(), "not json", "", "{\"cwd\": 5}"] {
        let out = hook(input, &unrelated);
        assert!(out.status.success(), "input {input:?}");
        assert!(out.stdout.is_empty(), "input {input:?}: {}", String::from_utf8_lossy(&out.stdout));
    }
    let ctx = env.path("demo-context/lore.toml");
    let manifest = std::fs::read_to_string(&ctx).unwrap();
    std::fs::write(&ctx, "not = [valid").unwrap();
    let out = hook(&cwd_json(&back), &unrelated);
    assert!(out.status.success() && out.stdout.is_empty(), "broken manifest");
    std::fs::write(&ctx, &manifest).unwrap();

    // Critical open risks show, the current repo's first; the size stays bounded regardless.
    std::fs::create_dir_all(env.path("demo-context/risks")).unwrap();
    let long = "Очень длинное описание риска ".repeat(20);
    for i in 0..40 {
        let module = if i == 39 { "back/core" } else { "front/app" };
        std::fs::write(
            env.path(&format!("demo-context/risks/r{i}.md")),
            format!("---\ntitle: R{i} {long}\nseverity: critical\nstatus: open\nfound: 2026-11-02\nmodules:\n- {module}\n---\n"),
        )
        .unwrap();
    }
    std::fs::write(
        env.path("demo-context/risks/calm.md"),
        "---\ntitle: Calm\nseverity: low\nstatus: open\nfound: 2026-11-02\n---\n",
    )
    .unwrap();
    let text = context(&cwd_json(&back), &unrelated);
    assert!(text.contains("Open critical risks (40)"), "{text}");
    assert!(text.contains("- R39 "), "current repo first: {text}");
    assert!(!text.contains("Calm"));
    let repos: String =
        (0..200).map(|i| format!("[[repos]]\nname = \"repo-{i}\"\ndescription = \"{}\"\n", "d".repeat(500))).collect();
    std::fs::write(&ctx, format!("{manifest}\n{repos}")).unwrap();
    let text = context(&cwd_json(&back), &unrelated);
    let tokens = lorebard_core::focus::estimate_tokens(&text);
    assert!(tokens <= 500, "{tokens} tokens:\n{text}");
}

#[test]
fn install_hooks_uses_the_given_dir() {
    let env = Env::new();
    let dir = env.path("claude");
    let flag = dir.to_str().unwrap();
    assert!(env.ok(&["install", "--hooks", "--claude-dir", flag]).contains("(added)"));
    assert!(env.ok(&["install", "--hooks", "--claude-dir", flag]).contains("already present"));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(v["hooks"]["SessionStart"][0]["hooks"][0]["command"], "lore hook session-start");
    assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["command"], "lore hook stop");
    assert_eq!(v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"], "lore hook user-prompt");
    assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][0]["command"], "lore hook pre-tool-use");
    assert_eq!(v["hooks"]["PreToolUse"][0]["matcher"], "Edit|Write|MultiEdit|NotebookEdit|Agent|Task");
    assert_eq!(v["hooks"]["SubagentStart"][0]["hooks"][0]["command"], "lore hook subagent-start");
}

/// Runs `lore hook <name>` with `input` on stdin, from a directory that belongs to no project.
fn run_hook(env: &Env, name: &str, input: &Value) -> Output {
    let unrelated = env.path("unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();
    let mut child = env
        .cmd(&unrelated, &["hook", name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

/// The context a hook added; empty when it stayed silent. A hook always exits 0.
fn hook_context(env: &Env, name: &str, event: &str, input: &Value) -> String {
    let out = stdout(run_hook(env, name, input));
    if out.trim().is_empty() {
        return String::new();
    }
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], event);
    v["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_string()
}

#[test]
fn pre_tool_use_hook_hints_on_the_first_edit_of_a_module() {
    let env = Env::new();
    let back = linked_project(&env);
    env.ok(&["-p", "demo", "module", "set", "back/api", "--summary", "HTTP endpoints for invoices"]);
    env.ok(&[
        "-p",
        "demo",
        "risk",
        "add",
        "--title",
        "Refund is not idempotent",
        "--severity",
        "high",
        "-m",
        "back/api",
    ]);
    let api = back.join("crates/api/src/refund.rs");
    let edit = |session: &str, tool: &str, args: Value| {
        let input = json!({"session_id": session, "cwd": back, "hook_event_name": "PreToolUse", "tool_name": tool,
            "tool_input": args, "tool_use_id": "toolu_1"});
        let out = stdout(run_hook(&env, "pre-tool-use", &input));
        if out.trim().is_empty() {
            return String::new();
        }
        let v: Value = serde_json::from_str(&out).unwrap();
        let hook = v["hookSpecificOutput"].as_object().unwrap();
        // Context only: nothing that could allow, deny or rewrite the edit.
        let keys: Vec<&str> = hook.keys().map(String::as_str).collect();
        assert_eq!(keys, ["hookEventName", "additionalContext"], "{v}");
        assert_eq!(v.as_object().unwrap().len(), 1, "{v}");
        hook["additionalContext"].as_str().unwrap().to_string()
    };
    // A file that does not exist yet (Write) is owned by its module too.
    let text = edit("e-1", "Write", json!({"file_path": api, "content": "fn refund() {}"}));
    for s in ["`refund.rs` belongs to module `back/api`", "HTTP endpoints for invoices", "open risk **high** Refund"] {
        assert!(text.contains(s), "missing `{s}` in\n{text}");
    }
    let same_module = back.join("crates/api/Cargo.toml");
    assert_eq!(edit("e-1", "Edit", json!({"file_path": same_module, "old_string": "a", "new_string": "b"})), "");
    assert_eq!(edit("e-1", "MultiEdit", json!({"file_path": api})), "", "once per module per session");
    assert!(edit("e-2", "Edit", json!({"file_path": api})).contains("back/api"), "a new session is told again");
    assert!(edit("e-1", "NotebookEdit", json!({"notebook_path": api})).is_empty());
    // The prompt brief and the edit hint share one memory.
    let prompt = json!({"session_id": "e-3", "cwd": back, "prompt": "Fix the invoices endpoints of the HTTP api"});
    assert!(hook_context(&env, "user-prompt", "UserPromptSubmit", &prompt).contains("`back/api`"));
    assert_eq!(edit("e-3", "Edit", json!({"file_path": api})), "");

    // Silent: other tools, files of no module, a module with nothing written about it, junk.
    assert_eq!(edit("e-4", "Bash", json!({"command": "rm -rf x", "file_path": api})), "");
    assert_eq!(edit("e-4", "Read", json!({"file_path": api})), "");
    assert_eq!(edit("e-4", "Edit", json!({"file_path": back.join("README.md")})), "");
    assert_eq!(edit("e-4", "Edit", json!({"file_path": back.join("crates/core/src/lib.rs")})), "");
    assert_eq!(edit("e-4", "Edit", json!({"file_path": env.path("elsewhere/x.rs")})), "");
    for input in [json!({"tool_name": "Edit"}), json!({"tool_name": "Edit", "tool_input": {"file_path": 7}}), json!([])]
    {
        let out = run_hook(&env, "pre-tool-use", &input);
        assert!(out.status.success() && out.stdout.is_empty(), "{input}");
    }
}

#[test]
fn subagent_start_hook_gives_the_map_and_a_task_brief() {
    let env = Env::new();
    let back = linked_project(&env);
    env.ok(&["-p", "demo", "module", "set", "back/api", "--summary", "HTTP endpoints for invoices and refunds"]);
    let spawn = |session: &str, agent: Option<&str>, prompt: &str| {
        let mut args = json!({"prompt": prompt, "description": "work"});
        if let Some(a) = agent {
            args["subagent_type"] = json!(a);
        }
        let input = json!({"session_id": session, "cwd": back, "hook_event_name": "PreToolUse", "tool_name": "Agent",
            "tool_input": args});
        let out = run_hook(&env, "pre-tool-use", &input);
        assert!(out.status.success() && out.stdout.is_empty(), "the Agent call itself gets nothing");
    };
    let start = |session: &str, id: &str, agent: &str| {
        let input = json!({"session_id": session, "cwd": back, "hook_event_name": "SubagentStart", "agent_id": id,
            "agent_type": agent});
        hook_context(&env, "subagent-start", "SubagentStart", &input)
    };
    let refunds = "Find why the refunds endpoint returns 500 for old invoices";
    spawn("a-1", Some("Explore"), refunds);
    spawn("a-1", None, "Bump the helm chart and the grafana dashboards");

    // No Agent call of this type was seen: the map only.
    let plan = start("a-1", "agent-0", "Plan");
    for s in ["Project `demo`", "Current repo: `back`", "lore tell --for", "You are a subagent"] {
        assert!(plan.contains(s), "missing `{s}` in\n{plan}");
    }
    assert!(!plan.contains("must record it") && !plan.contains("Modules it most likely touches"), "{plan}");

    let explore = start("a-1", "agent-1", "Explore");
    assert!(explore.contains("Project `demo`") && explore.contains("`back/api` **"), "{explore}");
    assert!(lorebard_core::focus::estimate_tokens(&explore) <= 1200, "{explore}");
    assert!(!start("a-1", "agent-2", "Explore").contains("`back/api` **"), "a task is paired with one subagent");
    // The default agent type had a task nothing in the project matches: the map only.
    let general = start("a-1", "agent-3", "general-purpose");
    assert!(general.contains("Project `demo`") && !general.contains("Modules it most likely touches"), "{general}");

    // The brief went to the subagent, not to the main conversation; the subagent is not told twice.
    let ask = |agent: Option<&str>| {
        let mut input = json!({"session_id": "a-1", "cwd": back, "prompt": refunds});
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
        }
        hook_context(&env, "user-prompt", "UserPromptSubmit", &input)
    };
    assert_eq!(ask(Some("agent-1")), "");
    assert!(ask(None).contains("`back/api`"));

    let unrelated = env.path("unrelated");
    for input in [json!({"cwd": unrelated, "agent_type": "Explore"}), json!("junk")] {
        let out = run_hook(&env, "subagent-start", &input);
        assert!(out.status.success() && out.stdout.is_empty(), "{input}");
    }
    // Without a session id there is no pairing, but the map still comes.
    assert!(hook_context(&env, "subagent-start", "SubagentStart", &json!({"cwd": back})).contains("Project `demo`"));
}

#[test]
fn stop_hook_asks_for_a_module_doc_once() {
    let env = Env::new();
    let back = linked_project(&env);
    // `back/core` is described; `back/api` is still the stub `lore scan` wrote.
    let body = env.path("core.md");
    std::fs::write(&body, "# Core\n\n## Purpose\n\nLedger arithmetic.\n").unwrap();
    env.ok(&["-p", "demo", "module", "set", "back/core", "--summary", "Ledger", "--body-file", body.to_str().unwrap()]);
    let transcript = env.path("transcript.jsonl");
    std::fs::write(&transcript, "").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let stop = |session: Option<&str>, active: bool| -> String {
        let mut input = json!({"cwd": back, "hook_event_name": "Stop", "stop_hook_active": active,
            "transcript_path": transcript});
        if let Some(s) = session {
            input["session_id"] = json!(s);
        }
        let out = stdout(run_hook(&env, "stop", &input));
        if out.trim().is_empty() {
            return String::new();
        }
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["decision"], "block");
        v["reason"].as_str().unwrap().to_string()
    };
    assert_eq!(stop(Some("d-1"), false), "", "nothing changed, nothing to ask");

    // Unlogged work in a described module: the log request only.
    std::fs::write(back.join("crates/core/lib.rs"), "// ledger\n").unwrap();
    let reason = stop(Some("d-1"), false);
    assert!(reason.contains("lore log") && !reason.contains("lore module set"), "{reason}");
    // Unlogged work in a module with an empty doc: also a request to describe it — once.
    std::fs::write(back.join("crates/api/handler.rs"), "// refunds\n").unwrap();
    let reason = stop(Some("d-1"), false);
    assert!(reason.contains("lore log") && reason.contains("lore module set"), "{reason}");
    assert!(reason.contains("`back/api`") && !reason.contains("`back/core`"), "{reason}");
    let again = stop(Some("d-1"), false);
    assert!(again.contains("lore log") && !again.contains("lore module set"), "asked once: {again}");
    assert_eq!(stop(Some("d-1"), true), "", "while continuing after a block nothing is repeated");

    // The agent logs the work against a module lore has never heard of ("no docs yet").
    let out =
        env.ok(&["-p", "demo", "log", "--title", "Refund handler", "-m", "back/api,back/Ghost", "--kind", "feature"]);
    assert!(out.contains("no docs yet for back/Ghost"), "{out}");
    let reason = stop(Some("d-1"), true);
    assert!(reason.contains("`back/ghost`") && !reason.contains("`back/api`"), "only the new one: {reason}");
    assert!(!reason.contains("lore log --kind"), "no log request while continuing: {reason}");
    assert_eq!(stop(Some("d-1"), true), "", "no loop");
    assert!(!stop(Some("d-1"), false).contains("lore module set"));

    // Another session is asked on its own; once the module is described nobody is.
    assert!(stop(Some("d-2"), true).contains("`back/api`, `back/ghost`"));
    // Without a session id only the first stop of a turn asks.
    assert!(stop(None, false).contains("lore module set"));
    assert_eq!(stop(None, true), "");
    for id in ["back/api", "back/ghost"] {
        env.ok(&["-p", "demo", "module", "set", id, "--summary", "Refunds", "--body-file", body.to_str().unwrap()]);
    }
    assert_eq!(stop(Some("d-3"), true), "");
}

#[test]
fn user_prompt_hook_briefs_once_per_session() {
    let env = Env::new();
    let back = linked_project(&env);
    env.ok(&["-p", "demo", "module", "set", "back/api", "--summary", "HTTP endpoints for invoices and refunds"]);
    env.ok(&["-p", "demo", "module", "set", "back/core", "--summary", "Ledger arithmetic and currency rounding"]);
    let ask = |session: &str, prompt: &str| {
        let input =
            json!({"session_id": session, "cwd": back, "hook_event_name": "UserPromptSubmit", "prompt": prompt});
        hook_context(&env, "user-prompt", "UserPromptSubmit", &input)
    };
    let prompt = "The refunds endpoint returns 500 for old invoices, please fix it";
    let text = ask("s-1", prompt);
    assert!(text.contains("`back/api`") && text.contains("HTTP endpoints for invoices"), "{text}");
    assert!(!text.contains("`back/core` **"), "only what matched:\n{text}");
    assert!(lorebard_core::focus::estimate_tokens(&text) <= 700, "{text}");
    assert!(env.path("lore-home/sessions/s-1.json").is_file(), "state lives in LORE_HOME");
    assert!(!env.path("demo-context/.lore/sessions").exists() && !env.path("demo-context/sessions").exists());

    assert_eq!(ask("s-1", prompt), "", "not repeated in the same session");
    assert!(ask("s-1", "Currency rounding in the ledger is off by a cent").contains("`back/core`"));
    assert!(ask("s-2", prompt).contains("`back/api`"), "another session gets it again");
    // A subagent has a context of its own.
    let sub = json!({"session_id": "s-1", "agent_id": "agent-9", "cwd": back, "prompt": prompt});
    assert!(hook_context(&env, "user-prompt", "UserPromptSubmit", &sub).contains("`back/api`"));
    // After a compaction the main conversation may be told again.
    run_hook(&env, "session-start", &json!({"session_id": "s-1", "cwd": back, "source": "compact"}));
    assert!(ask("s-1", prompt).contains("`back/api`"));

    for quiet in ["ok", "/clear", "continue please", "Bump the helm chart and the grafana dashboards"] {
        assert_eq!(ask("s-3", quiet), "", "{quiet:?}");
    }
    // Nothing usable: no prompt, no project, no JSON — silent success.
    let unrelated = env.path("unrelated");
    for input in
        [json!({"cwd": back}), json!({"cwd": unrelated, "prompt": prompt}), json!("junk"), json!({"prompt": 5})]
    {
        let out = run_hook(&env, "user-prompt", &input);
        assert!(out.status.success() && out.stdout.is_empty(), "{input}: {}", String::from_utf8_lossy(&out.stdout));
    }
    // A prompt without a session id still gets a brief; there is just nothing to remember.
    assert!(hook_context(&env, "user-prompt", "UserPromptSubmit", &json!({"cwd": back, "prompt": prompt}))
        .contains("`back/api`"));
}

#[test]
fn mcp_impact_and_refresh() {
    let env = Env::new();
    let _back = linked_project(&env);
    let call = |id: u32, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let resps = mcp(
        &env,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            call(2, "lore_impact", json!({"paths": [env.path("demo-back/crates/core/Cargo.toml")]})),
            call(3, "lore_refresh", json!({})),
        ],
    );
    let tools: Vec<&str> =
        resps[0]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(tools.contains(&"lore_impact") && tools.contains(&"lore_refresh"), "{tools:?}");
    assert!(text(&resps[1]).contains("`back/api` (direct"), "{}", text(&resps[1]));
    assert!(text(&resps[2]).contains("No stale modules"), "{}", text(&resps[2]));
}

#[test]
fn session_start_hook_does_not_wait_for_a_stdin_that_stays_open() {
    let env = Env::new();
    let mut child = env
        .cmd(env.tmp.path(), &["hook", "session-start"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let held_open = child.stdin.take();
    let started = std::time::Instant::now();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    drop(held_open);
}

#[test]
fn risks_reach_agents() {
    let env = Env::new();
    env.project();
    env.ok(&["-p", "demo", "scan"]);
    assert!(env.ok(&["-p", "demo", "risk", "list"]).contains("No risks found"), "no risks/ dir is fine");

    let add = |title: &str, severity: &str, module: &str| {
        env.ok(&["-p", "demo", "risk", "add", "--title", title, "--severity", severity, "-m", module])
    };
    let args = [
        "-p",
        "demo",
        "risk",
        "add",
        "--id",
        "api-race",
        "--title",
        "Гонка в API",
        "--severity",
        "critical",
        "-m",
        "back/api",
        "--files",
        "demo-back/crates/api/src/lib.rs:12",
        "--problem",
        "Две записи",
        "--symptoms",
        "Теряется",
        "--fix",
        "Лочить",
        "--found",
        "2026-11-02",
    ];
    assert!(env.ok(&args).contains("recorded risks/api-race.md"));
    add("Мелкое в API", "low", "back/api");
    add("Не про этот модуль", "high", "back/core");
    env.fails(&["-p", "demo", "risk", "add", "--title", "x", "--severity", "high", "-m", "back/ghost"]);
    assert!(env
        .fails(&["-p", "demo", "risk", "add", "--title", "x", "--severity", "huge", "-m", "back/api"])
        .contains("unknown severity"));

    let shown = env.ok(&["-p", "demo", "risk", "show", "api-race"]);
    assert!(shown.contains("severity: critical") && shown.contains("## Как проявляется\n\nТеряется"), "{shown}");

    let brief = env.ok(&["-p", "demo", "brief", "-m", "back/api", "--budget", "2000"]);
    let (top, low) = (brief.find("Гонка в API").unwrap(), brief.find("Мелкое в API").unwrap());
    assert!(top < low, "{brief}");
    assert!(brief.contains("`demo-back/crates/api/src/lib.rs:12`"), "{brief}");
    assert!(!brief.contains("Не про этот модуль"), "{brief}");

    let list: Value =
        serde_json::from_str(&env.ok(&["-p", "demo", "risk", "list", "-m", "back/api", "--json"])).unwrap();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["id"], "api-race");
    assert_eq!(list[0]["locations"][0]["line"], 12);
    assert!(list[0]["locations"][0]["abs"].as_str().unwrap().ends_with("/demo-back/crates/api/src/lib.rs"));

    assert!(env.ok(&["-p", "demo", "risk", "set", "api-race", "--status", "fixed"]).contains("now fixed"));
    let open = env.ok(&["-p", "demo", "risk", "list", "--status", "open", "--severity", "low"]);
    assert!(open.contains("Мелкое в API") && !open.contains("Гонка в API"), "{open}");
    assert!(!env.ok(&["-p", "demo", "brief", "-m", "back/api", "--budget", "2000"]).contains("Гонка в API"));

    let call = |id: u32, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "lore_risks", "arguments": args}});
    let resps = mcp(
        &env,
        &[
            call(1, json!({"module": "back/api"})),
            call(2, json!({"status": "all", "module": "back/api"})),
            call(3, json!({"id": "api-race"})),
            call(4, json!({"status": "nope"})),
        ],
    );
    assert!(text(&resps[0]).contains("Мелкое") && !text(&resps[0]).contains("Гонка"), "{}", resps[0]);
    assert!(text(&resps[1]).contains("Гонка"), "{}", resps[1]);
    assert!(text(&resps[2]).contains("## Проблема"), "{}", resps[2]);
    assert_eq!(resps[3]["result"]["isError"], true);

    assert!(env.ok(&["-p", "demo", "doctor"]).contains("3 risks"));
    let file = env.path("demo-context/risks/broken.md");
    std::fs::write(file, "---\nid: broken\ntitle: t\nseverity: urgent\nstatus: open\nfound: 2026-11-02\n---\n")
        .unwrap();
    let out = env.run_in(env.tmp.path(), &["-p", "demo", "doctor"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("risks/broken.md"));
}

#[test]
fn dead_code_report() {
    let env = Env::new();
    let w = |rel: &str, s: &str| {
        let p = env.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    w("web/package.json", r#"{"name":"web","main":"dist/main.js"}"#);
    w("web/src/main.ts", "import { used } from './modules/a/a';\nused();");
    w("web/src/modules/a/a.ts", "export function used() {}\nexport function forgotten() {}");
    w("web/src/modules/b/b.ts", "export const orphan = 1;");
    env.ok(&["init", "dead-context", "--name", "dead"]);
    env.ok(&["-p", "dead", "repo", "add", "web", "--path", env.path("web").to_str().unwrap()]);
    env.ok(&["-p", "dead", "scan"]);

    let out = env.ok(&["-p", "dead", "dead"]);
    assert!(
        out.contains("Unreachable files: 1") && out.contains("web/src/modules/b/b.ts") && out.contains("[web/b]"),
        "{out}"
    );
    assert!(out.contains("Unused exports: 1") && out.contains("function forgotten"), "{out}");
    let json: Value = serde_json::from_str(&env.ok(&["-p", "dead", "dead", "-m", "web/a", "--json"])).unwrap();
    assert_eq!(json["files"].as_array().unwrap().len(), 0, "module filter");
    assert_eq!(json["exports"][0]["name"], "forgotten");
}

#[test]
fn api_links_between_repos() {
    let env = Env::new();
    let w = |rel: &str, s: &str| {
        let p = env.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    w("b/src/main.ts", "app.setGlobalPrefix('/v1');");
    w(
        "b/src/modules/users/users.controller.ts",
        r#"@Controller("users")
export class UsersController {
  @Get(":id") one() {}
  @Delete(":id") drop() {}
  @Post("webhook") hook() {}
}"#,
    );
    w(
        "f/src/services/users.ts",
        "const http = axios.create({ baseURL: import.meta.env.VITE_URL })\n\
         export const one = (id) => http.get(`users/${id}`)\n\
         export const gone = () => http.get('reports')\n",
    );
    env.ok(&["init", "api-context", "--name", "demo"]);
    let p = |name: &str| env.path(name).to_str().unwrap().to_string();
    env.ok(&["-p", "demo", "repo", "add", "back", "--path", &p("b")]);
    env.ok(&["-p", "demo", "repo", "add", "front", "--path", &p("f")]);
    env.ok(&["-p", "demo", "module", "set", "back/users", "--paths", "src/modules/users"]);
    env.ok(&["-p", "demo", "module", "set", "front/other"]);
    let deps = "front/other";
    env.ok(&["-p", "demo", "module", "set", "front/services", "--paths", "src/services", "--depends-on", deps]);

    let out = env.ok(&["-p", "demo", "api"]);
    assert!(out.contains("1 of 2 calls") && out.contains("front/services → back/users  (1)"), "{out}");
    assert!(out.contains("GET /v1/users/:id  (src/services/users.ts:2)"), "{out}");
    let out = env.ok(&["-p", "demo", "api", "--unused"]);
    assert!(out.contains("Unused endpoints: 1 (1 more") && out.contains("DELETE /v1/users/:id"), "{out}");
    assert!(out.contains("[webhook]") && !out.contains("Links:"), "{out}");
    let out = env.ok(&["-p", "demo", "api", "--unmatched"]);
    assert!(out.contains("GET /reports") && !out.contains("Unused"), "{out}");

    let graph = || env.ok(&["-p", "demo", "graph"]);
    assert!(!graph().contains("→ back/users"), "reading must not write");
    let out = env.ok(&["-p", "demo", "api", "--write"]);
    assert!(out.contains("front/services  + back/users") && out.contains("1 module(s)"), "{out}");
    let g = graph();
    assert!(g.contains("front/services → back/users, front/other"), "added, nothing removed: {g}");
    let out = env.ok(&["-p", "demo", "api", "--write"]);
    assert!(out.contains("0 module(s)"), "idempotent: {out}");

    let dead: Value = serde_json::from_str(&env.ok(&["-p", "demo", "dead", "--json"])).unwrap();
    assert_eq!(dead["endpoints"].as_array().unwrap().len(), 2);
    let replies = mcp(
        &env,
        &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "lore_api", "arguments": {"view": "unused"}}})],
    );
    assert!(replies.iter().any(|r| r["result"].to_string().contains("DELETE /v1/users/:id")), "{replies:?}");

    // Without a client's checkout nothing can be called unused.
    env.ok(&["-p", "demo", "repo", "add", "mobile"]);
    let out = env.ok(&["-p", "demo", "api", "--unused"]);
    assert!(out.contains("not computed: mobile") && !out.contains("DELETE"), "{out}");
}

#[test]
fn log_syncs_the_context_repo_when_asked_to() {
    let env = Env::new();
    env.project();
    let ctx = env.path("demo-context");
    let origin = env.path("origin.git");
    let sh = |dir: &Path, args: &[&str]| -> String {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    sh(env.tmp.path(), &["init", "-q", "--bare", origin.to_str().unwrap()]);
    for args in [["config", "user.name", "T"], ["config", "user.email", "t@example.com"]] {
        sh(&ctx, &args);
    }
    sh(&ctx, &["remote", "add", "origin", origin.to_str().unwrap()]);
    let log = |title: &str| env.ok(&["-p", "demo", "log", "--kind", "note", "--title", title]);
    let pushed = || sh(&origin, &["log", "--format=%s", "--all"]);
    let dirty = || !sh(&ctx, &["status", "--porcelain"]).is_empty();

    // Off by default: the entry stays uncommitted until `lore sync`.
    let out = log("First");
    assert!(out.contains("recorded log/") && !out.contains("auto-sync"), "{out}");
    assert!(dirty());

    assert!(env.ok(&["-p", "demo", "sync", "--on-log", "on"]).contains("is on for the project"));
    assert!(std::fs::read_to_string(ctx.join("lore.toml")).unwrap().contains("[sync]\non_log = true"));
    let out = log("Second");
    assert!(out.contains("auto-sync: committed: lore: log ") && out.contains("synced with origin"), "{out}");
    assert!(!dirty(), "everything is committed");
    assert!(pushed().contains("lore: log "), "and pushed: {}", pushed());
    // The next one goes through the upstream the first push set.
    assert!(log("Third").contains("synced with origin"));
    assert_eq!(pushed().lines().count(), 2);

    // A push that fails does not fail the command or lose the entry.
    sh(&ctx, &["remote", "set-url", "origin", env.path("gone.git").to_str().unwrap()]);
    let out = log("Fourth");
    assert!(out.contains("recorded log/") && out.contains("auto-sync failed"), "{out}");
    assert!(out.contains("lore sync"), "says how to share it later: {out}");
    assert!(env.ok(&["-p", "demo", "changes"]).contains("Fourth"));
    assert!(!dirty(), "it is committed locally");
    assert_eq!(pushed().lines().count(), 2);

    // The MCP tool does the same, and its stdout stays valid JSON-RPC.
    let call = |id: u32, title: &str| {
        let args = json!({"title": title, "kind": "note", "request": "r", "reason": "y", "changes": "c"});
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "lore_log_change", "arguments": args}})
    };
    let failed = mcp(&env, &[call(1, "Fifth")]);
    assert!(text(&failed[0]).contains("Recorded log/") && text(&failed[0]).contains("auto-sync failed"), "{failed:?}");
    assert!(failed[0]["result"]["isError"].is_null(), "the entry was recorded: {failed:?}");
    sh(&ctx, &["remote", "set-url", "origin", origin.to_str().unwrap()]);
    let ok = mcp(&env, &[call(2, "Sixth")]);
    assert!(text(&ok[0]).contains("synced with origin"), "{ok:?}");
    assert_eq!(pushed().lines().count(), 5, "the push brought the earlier local commits along");

    // This machine can opt out of what the project asks for.
    let out = env.ok(&["-p", "demo", "sync", "--on-log", "off", "--local"]);
    assert!(out.contains("is off for this machine"), "{out}");
    assert!(!log("Seventh").contains("auto-sync") && dirty());
    let out = env.ok(&["-p", "demo", "sync", "--on-log", "on"]);
    assert!(out.contains("local.toml on this machine says otherwise"), "{out}");
    env.fails(&["-p", "demo", "sync", "--local"]);
}
