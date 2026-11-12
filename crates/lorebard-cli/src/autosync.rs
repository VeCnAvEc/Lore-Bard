//! Background pull for `lore serve --sync N`: keeps the context repo fresh, never commits or pushes.

use crate::git;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub repo: bool,
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    /// `git status --porcelain` lines, capped at [`MAX_DIRTY`].
    pub dirty: Vec<String>,
    pub dirty_count: usize,
    /// Minutes between automatic pulls; `None` when auto-sync is off.
    pub interval_minutes: Option<u64>,
    pub running: bool,
    pub last_run: Option<DateTime<Utc>>,
    pub last_ok: Option<bool>,
    pub last_message: Option<String>,
}

const MAX_DIRTY: usize = 50;

/// When the last pull ran, whether it succeeded, and its message.
type LastRun = (Option<DateTime<Utc>>, Option<bool>, Option<String>);

/// Result of the last pull, shared between the timer, the API and status reads.
#[derive(Default)]
pub struct Syncer {
    interval: Option<u64>,
    last: Mutex<LastRun>,
    /// Held while a pull runs, so the timer and the button never overlap.
    busy: Mutex<()>,
}

/// Git without prompts: offline or missing credentials must fail fast, not hang the server.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(dir).env("GIT_TERMINAL_PROMPT", "0");
    let custom_ssh = std::env::var_os("GIT_SSH_COMMAND").is_some()
        || Command::new("git")
            .args(["config", "core.sshCommand"])
            .current_dir(dir)
            .output()
            .is_ok_and(|o| o.status.success());
    if !custom_ssh {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let out = cmd.output().map_err(|e| format!("git не запустился: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().filter(|l| !l.starts_with("hint:")).collect::<Vec<_>>().join("\n").trim().to_string())
    }
}

impl Syncer {
    pub fn new(interval: Option<u64>) -> Arc<Self> {
        Arc::new(Self { interval: interval.filter(|m| *m > 0), ..Default::default() })
    }

    pub fn status(&self, dir: &Path) -> Status {
        let (last_run, last_ok, last_message) = self.last.lock().unwrap().clone();
        let mut s = Status {
            interval_minutes: self.interval,
            running: self.busy.try_lock().is_err(),
            last_run,
            last_ok,
            last_message,
            ..Default::default()
        };
        if !git::is_repo(dir) {
            return s;
        }
        s.repo = true;
        s.remote = git::remote_url(dir);
        s.branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().filter(|b| b != "HEAD");
        s.upstream = git(dir, &["rev-parse", "--abbrev-ref", "@{u}"]).ok();
        if s.upstream.is_some() {
            if let Ok(counts) = git(dir, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]) {
                let mut it = counts.split_whitespace().map(|n| n.parse().unwrap_or(0));
                s.ahead = it.next().unwrap_or(0);
                s.behind = it.next().unwrap_or(0);
            }
        }
        if let Ok(porcelain) = git(dir, &["status", "--porcelain"]) {
            let lines: Vec<&str> = porcelain.lines().filter(|l| !l.is_empty()).collect();
            s.dirty_count = lines.len();
            s.dirty = lines.into_iter().take(MAX_DIRTY).map(String::from).collect();
        }
        s
    }

    /// `git pull --rebase --autostash` when there is a remote; a failed rebase is aborted.
    pub fn pull(&self, dir: &Path) -> Status {
        let result = {
            let _guard = self.busy.lock().unwrap();
            pull(dir)
        };
        if let Some((ok, message)) = result {
            *self.last.lock().unwrap() = (Some(Utc::now()), Some(ok), Some(message));
        }
        self.status(dir)
    }

    /// Pulls every `interval` minutes until the server stops.
    pub fn spawn(self: &Arc<Self>, dir: PathBuf) {
        let Some(minutes) = self.interval else { return };
        let me = self.clone();
        std::thread::spawn(move || loop {
            if let Status { last_ok: Some(false), last_message: Some(m), .. } = me.pull(&dir) {
                eprintln!("lore: auto-sync failed: {m}");
            }
            std::thread::sleep(Duration::from_secs(minutes * 60));
        });
    }
}

/// `None` when there is nothing to pull from (not a repo / no remote).
pub(crate) fn pull(dir: &Path) -> Option<(bool, String)> {
    if !git::is_repo(dir) || git::remote_url(dir).is_none() {
        return None;
    }
    if git(dir, &["rev-parse", "--abbrev-ref", "@{u}"]).is_err() {
        return Some(match git(dir, &["fetch", "-q", "origin"]) {
            Ok(_) => (true, "fetch выполнен; у ветки нет upstream — pull пропущен".into()),
            Err(e) => (false, e),
        });
    }
    match git(dir, &["pull", "--rebase", "--autostash", "-q"]) {
        Ok(_) => Some((true, "обновлено".into())),
        Err(e) => {
            let git_dir =
                git(dir, &["rev-parse", "--git-dir"]).map(|d| dir.join(d)).unwrap_or_else(|_| dir.join(".git"));
            if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
                let _ = git(dir, &["rebase", "--abort"]);
                return Some((false, format!("конфликт при rebase — pull отменён, локальные файлы не тронуты; разрешите вручную: git pull --rebase\n{e}")));
            }
            Some((false, e))
        }
    }
}
