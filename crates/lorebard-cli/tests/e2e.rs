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
