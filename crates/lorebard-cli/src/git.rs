use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    Command::new("git").args(args).current_dir(dir).output().context("failed to run git — is it installed?")
}

fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git(dir, args)?;
    if !out.status.success() {
        bail!("git {} failed:\n{}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn is_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"]).map(|o| o.status.success()).unwrap_or(false)
}

pub fn init(dir: &Path) -> Result<()> {
    run(dir, &["init", "-q"]).map(|_| ())
}

pub fn clone(url: &str, dest: &Path) -> Result<()> {
    let status = Command::new("git").args(["clone", url]).arg(dest).status().context("failed to run git")?;
    if !status.success() {
        bail!("git clone failed");
    }
    Ok(())
}

pub fn remote_url(dir: &Path) -> Option<String> {
    run(dir, &["remote", "get-url", "origin"]).ok().filter(|s| !s.is_empty())
}

/// Commit everything, then pull --rebase and push when a remote exists.
pub fn sync(dir: &Path, message: &str) -> Result<()> {
    let mut done = vec![];
    let result = sync_steps(dir, message, false, &mut done);
    for line in done {
        println!("{line}");
    }
    result
}

/// [`sync`] for when nobody is at the terminal (after `lore log`, inside the MCP server): git
/// never prompts, a failed rebase is aborted and nothing is printed. `Ok` is what was done.
pub fn sync_quiet(dir: &Path, message: &str) -> Result<String> {
    let mut done = vec![];
    sync_steps(dir, message, true, &mut done)?;
    Ok(done.join("; "))
}

/// The steps of a sync; `done` gets a line for each finished one, also when a later step fails.
fn sync_steps(dir: &Path, message: &str, quiet: bool, done: &mut Vec<String>) -> Result<()> {
    let step = |args: &[&str]| -> Result<String> {
        if quiet {
            crate::autosync::git(dir, args).map_err(|e| anyhow::anyhow!("git {} failed: {e}", args.join(" ")))
        } else {
            run(dir, args)
        }
    };
    if !is_repo(dir) {
        bail!("{} is not a git repository — run `git init` and add a remote", dir.display());
    }
    step(&["add", "-A"])?;
    if !step(&["status", "--porcelain"])?.is_empty() {
        step(&["commit", "-q", "-m", message])?;
        done.push(format!("committed: {message}"));
    } else {
        done.push("nothing to commit".into());
    }
    if remote_url(dir).is_none() {
        done.push("no `origin` remote — skipped pull/push".into());
        return Ok(());
    }
    let has_upstream = git(dir, &["rev-parse", "--abbrev-ref", "@{u}"])?.status.success();
    if !has_upstream {
        step(&["push", "-q", "-u", "origin", "HEAD"])?;
    } else if quiet {
        if let Some((false, why)) = crate::autosync::pull(dir) {
            bail!("pull failed: {why}");
        }
        step(&["push", "-q"])?;
    } else {
        step(&["pull", "--rebase", "-q"])?;
        step(&["push", "-q"])?;
    }
    done.push("synced with origin".into());
    Ok(())
}

/// Shares a freshly recorded entry when the project asks for it (`[sync] on_log`). `None` when
/// that is off. A failure is reported, never returned: the entry is on disk either way.
pub fn sync_after_log(ws: &lorebard_core::Workspace, entry_id: &str) -> Option<String> {
    if !ws.sync_on_log() {
        return None;
    }
    Some(match sync_quiet(&ws.root, &format!("lore: log {entry_id}")) {
        Ok(done) => format!("auto-sync: {done}"),
        Err(e) => format!("auto-sync failed — the entry is saved locally, share it later with `lore sync`: {e:#}"),
    })
}
