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
    if !is_repo(dir) {
        bail!("{} is not a git repository — run `git init` and add a remote", dir.display());
    }
    run(dir, &["add", "-A"])?;
    if !run(dir, &["status", "--porcelain"])?.is_empty() {
        run(dir, &["commit", "-q", "-m", message])?;
        println!("committed: {message}");
    } else {
        println!("nothing to commit");
    }
    if remote_url(dir).is_none() {
        println!("no `origin` remote — skipped pull/push");
        return Ok(());
    }
    let has_upstream = git(dir, &["rev-parse", "--abbrev-ref", "@{u}"])?.status.success();
    if has_upstream {
        run(dir, &["pull", "--rebase", "-q"])?;
        run(dir, &["push", "-q"])?;
    } else {
        run(dir, &["push", "-q", "-u", "origin", "HEAD"])?;
    }
    println!("synced with origin");
    Ok(())
}
