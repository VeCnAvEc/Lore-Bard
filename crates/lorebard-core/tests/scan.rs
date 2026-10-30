use lorebard_core::scan::{detect_stack, scan_repo};
use std::fs;
use std::path::Path;

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn ids(root: &Path) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<_> =
        scan_repo("back", root).unwrap().candidates.into_iter().map(|c| (c.id, c.depends_on)).collect();
    out.sort();
    out
}

#[test]
fn cargo_workspace_members_and_path_deps() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    write(r, "Cargo.toml", "[workspace]\nmembers = [\"crates/*\", \"tools/cli\"]\n");
    write(r, "crates/core/Cargo.toml", "[package]\nname = \"core\"\n");
    write(
        r,
        "crates/api/Cargo.toml",
        "[package]\nname = \"api\"\n[dependencies]\ncore = { path = \"../core\" }\nserde = \"1\"\n",
    );
    write(r, "crates/not-a-crate/readme.md", "");
    write(
        r,
        "tools/cli/Cargo.toml",
        "[package]\nname=\"cli\"\n[dev-dependencies]\napi = { path = \"../../crates/api\" }\n",
    );

    let res = scan_repo("back", r).unwrap();
    assert_eq!(res.stack, vec!["rust"]);
    let c = res.candidates.iter().find(|c| c.id == "back/cli").unwrap();
    assert_eq!(c.paths, vec!["tools/cli"]);
    assert_eq!(c.title, "cli");
    assert_eq!(
        ids(r),
        vec![
            ("back/api".into(), vec!["back/core".into()]),
            ("back/cli".into(), vec!["back/api".into()]),
            ("back/core".into(), vec![]),
        ]
    );
}

#[test]
fn npm_workspaces_and_internal_deps() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    write(r, "package.json", r#"{"name":"mono","workspaces":["packages/*","apps/web"]}"#);
    write(r, "tsconfig.json", "{}");
    write(r, "packages/ui/package.json", r#"{"name":"@acme/ui","dependencies":{"react":"18"}}"#);
    write(r, "packages/utils/package.json", r#"{"name":"@acme/utils"}"#);
    write(r, "packages/node_modules/x/package.json", r#"{"name":"x"}"#);
    write(
        r,
        "apps/web/package.json",
        r#"{"name":"web","dependencies":{"@acme/ui":"*"},"devDependencies":{"@acme/utils":"*"}}"#,
    );

    let res = scan_repo("front", r).unwrap();
    assert_eq!(res.stack, vec!["typescript"]);
    let web = res.candidates.iter().find(|c| c.id == "front/web").unwrap();
    assert_eq!(web.title, "web");
    assert_eq!(web.paths, vec!["apps/web"]);
    let mut deps = web.depends_on.clone();
    deps.sort();
    assert_eq!(deps, vec!["front/ui", "front/utils"]);
    assert_eq!(res.candidates.len(), 3, "node_modules skipped");

    // `workspaces: { packages: [...] }` form
    write(r, "package.json", r#"{"name":"mono","workspaces":{"packages":["packages/*"]}}"#);
    assert_eq!(scan_repo("front", r).unwrap().candidates.len(), 2);
}

#[test]
fn fallback_source_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    for d in ["src/modules/auth", "src/modules/Billing Service", "src/other", "node_modules/x", ".git/x"] {
        fs::create_dir_all(r.join(d)).unwrap();
    }
    let res = scan_repo("back", r).unwrap();
    let mut got: Vec<(&str, &str)> = res.candidates.iter().map(|c| (c.id.as_str(), c.paths[0].as_str())).collect();
    got.sort();
    assert_eq!(got, vec![("back/auth", "src/modules/auth"), ("back/billing-service", "src/modules/Billing Service")]);

    // no known source root: top-level dirs minus noise
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    for d in ["server", "web", "docs", "target", ".github"] {
        fs::create_dir_all(r.join(d)).unwrap();
    }
    assert_eq!(ids(r).into_iter().map(|(id, _)| id).collect::<Vec<_>>(), vec!["back/server", "back/web"]);
}

#[test]
fn duplicate_ids_are_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    write(r, "Cargo.toml", "[workspace]\nmembers = [\"a/core\", \"b/*\"]\n");
    write(r, "a/core/Cargo.toml", "[package]\nname=\"core\"\n");
    write(r, "b/api/Cargo.toml", "[package]\nname=\"api\"\n");
    write(r, "b/core/Cargo.toml", "[package]\nname=\"core2\"\n");
    let res = scan_repo("x", r).unwrap();
    let mut got: Vec<&str> = res.candidates.iter().map(|c| c.id.as_str()).collect();
    got.sort();
    assert_eq!(got, vec!["x/api", "x/core"]);
}

#[test]
fn stack_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    assert!(detect_stack(r).is_empty());
    write(r, "package.json", r#"{"dependencies":{"next":"14","react":"18","@nestjs/core":"10"}}"#);
    assert_eq!(detect_stack(r), vec!["node", "next", "react", "nestjs"]);
    write(r, "go.mod", "module x");
    write(r, "pyproject.toml", "");
    write(r, "requirements.txt", "");
    assert_eq!(detect_stack(r), vec!["node", "next", "react", "nestjs", "go", "python"], "python listed once");
    assert!(scan_repo("x", &r.join("missing")).is_err());
}

#[test]
fn large_module_folders_are_not_truncated() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    for i in 0..120 {
        fs::create_dir_all(r.join(format!("src/modules/m{i:03}"))).unwrap();
    }
    let res = scan_repo("back", r).unwrap();
    assert_eq!(res.candidates.len(), 120);
    assert_eq!(res.skipped, 0);
}
