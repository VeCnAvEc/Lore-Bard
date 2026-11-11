//! Registry tests mutate the process-wide `LORE_HOME`, so they live in one test function.

use lorebard_core::config::RepoSpec;
use lorebard_core::registry::Registry;
use lorebard_core::Workspace;
use std::fs;

#[test]
fn registry_in_lore_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::env::set_var("LORE_HOME", &home);

    assert!(Registry::load().unwrap().projects.is_empty(), "missing file = empty registry");

    let mut ws = Workspace::init(&tmp.path().join("shop-context"), "shop", "").unwrap();
    let back = tmp.path().join("code").join("shop-back");
    fs::create_dir_all(back.join("src").join("deep")).unwrap();
    ws.add_repo(RepoSpec { name: "back".into(), url: None, stack: vec![], description: String::new() }, Some(&back))
        .unwrap();
    let other = Workspace::init(&tmp.path().join("blog-context"), "blog", "").unwrap();

    Registry::register("shop", &ws.root).unwrap();
    Registry::register("blog", &other.root).unwrap();
    assert!(home.join("registry.toml").is_file());

    let reg = Registry::load().unwrap();
    assert_eq!(reg.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["blog", "shop"]);
    assert_eq!(reg.by_name("SHOP").unwrap().root, ws.root);
    assert!(reg.by_name("nope").is_none());

    assert_eq!(reg.find_by_cwd(&back.join("src").join("deep")), Some(ws.root.clone()));
    assert_eq!(reg.find_by_cwd(&ws.root.join("modules")), Some(ws.root.clone()));
    assert_eq!(reg.find_by_cwd(&other.root), Some(other.root.clone()));
    assert_eq!(reg.find_by_cwd(tmp.path()), None);

    // a linked git worktree of a linked repo resolves to the same project
    let git = |dir: &std::path::Path, args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@x"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&back, &["init", "-q"]);
    fs::write(back.join("src").join("deep").join("a.ts"), "x").unwrap();
    git(&back, &["add", "-A"]);
    git(&back, &["commit", "-q", "-m", "init"]);
    let wt = tmp.path().join("worktrees").join("feature");
    git(&back, &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()]);
    assert_eq!(reg.find_by_cwd(&wt), Some(ws.root.clone()));
    assert_eq!(reg.find_by_cwd(&wt.join("src").join("deep")), Some(ws.root.clone()));
    assert_eq!(reg.find_by_cwd(&tmp.path().join("worktrees")), None);

    // re-registering under a new name replaces the old entry for the same root
    Registry::register("shop2", &ws.root).unwrap();
    let reg = Registry::load().unwrap();
    assert_eq!(reg.projects.len(), 2);
    assert!(reg.by_name("shop").is_none() && reg.by_name("shop2").is_some());

    // projects whose root disappeared are ignored by cwd lookup
    fs::remove_dir_all(&other.root).unwrap();
    assert_eq!(Registry::load().unwrap().find_by_cwd(&back), Some(ws.root.clone()));

    std::env::remove_var("LORE_HOME");
}
