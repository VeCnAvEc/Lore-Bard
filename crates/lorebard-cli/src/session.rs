//! What the hooks remember about one Claude Code session, so they do not repeat themselves:
//! `<LORE_HOME>/sessions/<session id>.json`. Machine-local and disposable — losing a file only
//! means a module is shown once more.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The reader of the main conversation; a subagent is known by its `agent_id`.
pub const MAIN: &str = "main";
const KEEP: Duration = Duration::from_secs(14 * 24 * 3600);
/// A subagent starts right after its `Agent` call; a task older than this was never picked up.
const TASK_TTL: u64 = 600;
const MAX_TASKS: usize = 40;
const MAX_TASK_CHARS: usize = 2000;
const LOCK_WAIT: Duration = Duration::from_millis(400);
const LOCK_STALE: Duration = Duration::from_secs(5);

/// The task of a subagent that is about to start, as given to the `Agent` tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Task {
    agent_type: String,
    prompt: String,
    /// Unix seconds.
    at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    /// reader ([`MAIN`] or an agent id) -> ids of the modules it was told about
    #[serde(default)]
    delivered: BTreeMap<String, BTreeSet<String>>,
    /// Tasks handed to the `Agent` tool whose subagents have not started yet, oldest first.
    #[serde(default)]
    tasks: Vec<Task>,
    /// Modules the Stop hook already asked this session to describe.
    #[serde(default)]
    asked_docs: BTreeSet<String>,
}

pub struct Session {
    path: PathBuf,
    data: Data,
}

/// Who a hook speaks to: the subagent it fired in, or the main conversation.
pub fn reader(input: &Value) -> &str {
    input["agent_id"].as_str().filter(|a| !a.is_empty()).unwrap_or(MAIN)
}

impl Session {
    /// The state of `session_id` under `dir`; `None` for an id that cannot be a file name.
    /// A missing or broken file is an empty state.
    pub fn open(dir: &Path, session_id: &str) -> Option<Self> {
        let ok = !session_id.is_empty()
            && session_id.len() <= 128
            && session_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !ok {
            return None;
        }
        let path = dir.join(format!("{session_id}.json"));
        let data = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Some(Self { path, data })
    }

    /// The state of the session a hook fired in (`session_id` of the hook input).
    pub fn of_hook(input: &Value) -> Option<Self> {
        let dir = lorebard_core::registry::home_dir().ok()?.join("sessions");
        Self::open(&dir, input["session_id"].as_str()?)
    }

    /// Changes the state of the hook's session under a lock: hooks of parallel tool calls run at
    /// the same time, and each must see what the others wrote. `None` without a usable session id.
    pub fn update<T>(input: &Value, change: impl FnOnce(&mut Session) -> T) -> Option<T> {
        let dir = lorebard_core::registry::home_dir().ok()?.join("sessions");
        Self::update_in(&dir, input["session_id"].as_str()?, change)
    }

    pub fn update_in<T>(dir: &Path, session_id: &str, change: impl FnOnce(&mut Session) -> T) -> Option<T> {
        Self::open(dir, session_id)?;
        let _ = std::fs::create_dir_all(dir);
        let lock = dir.join(format!("{session_id}.lock"));
        let started = std::time::Instant::now();
        // Best effort: after a short wait (or next to a lock a dead hook left) go on without it.
        let locked = loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(_) => break true,
                Err(_) if started.elapsed() > LOCK_WAIT => break false,
                Err(_) => {
                    let age = std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                    if age.is_some_and(|a| a > LOCK_STALE) {
                        let _ = std::fs::remove_file(&lock);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        let mut state = Self::open(dir, session_id)?;
        let out = change(&mut state);
        let _ = state.save();
        if locked {
            let _ = std::fs::remove_file(&lock);
        }
        Some(out)
    }

    /// Remembers the task of a subagent the `Agent` tool is about to start.
    pub fn stash_task(&mut self, agent_type: &str, prompt: &str) {
        let at = now();
        self.data.tasks.retain(|t| at.saturating_sub(t.at) <= TASK_TTL);
        let prompt = prompt.chars().take(MAX_TASK_CHARS).collect();
        self.data.tasks.push(Task { agent_type: agent_type.to_string(), prompt, at });
        let extra = self.data.tasks.len().saturating_sub(MAX_TASKS);
        self.data.tasks.drain(..extra);
    }

    /// The oldest waiting task for a subagent of `agent_type` — the one whose `Agent` call came
    /// first. `SubagentStart` does not say which call started the subagent, so siblings of one
    /// type started together are paired in order.
    pub fn take_task(&mut self, agent_type: &str) -> Option<String> {
        let at = now();
        self.data.tasks.retain(|t| at.saturating_sub(t.at) <= TASK_TTL);
        let i = self.data.tasks.iter().position(|t| t.agent_type == agent_type)?;
        Some(self.data.tasks.remove(i).prompt)
    }

    /// The first `max` of `modules` this session was not yet asked to describe; they count as
    /// asked from now on, so the request is never repeated.
    pub fn ask_docs(&mut self, modules: &[String], max: usize) -> Vec<String> {
        let new: Vec<String> =
            modules.iter().filter(|m| !self.data.asked_docs.contains(*m)).take(max).cloned().collect();
        self.data.asked_docs.extend(new.iter().cloned());
        new
    }

    /// Modules `reader` was already told about.
    pub fn seen(&self, reader: &str) -> HashSet<String> {
        self.data.delivered.get(reader).map(|ids| ids.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn mark(&mut self, reader: &str, modules: &[String]) {
        self.data.delivered.entry(reader.to_string()).or_default().extend(modules.iter().cloned());
    }

    /// The reader lost its context (compaction, `/clear`): everything may be told again.
    pub fn forget(&mut self, reader: &str) {
        self.data.delivered.remove(reader);
    }

    /// Writes through a temp file, so a hook running in parallel never reads half a file.
    pub fn save(&self) -> std::io::Result<()> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, serde_json::to_string(&self.data)?)?;
        std::fs::rename(&tmp, &self.path)
    }

    /// Removes the state of sessions untouched for two weeks.
    pub fn prune(dir: &Path) {
        let Ok(files) = std::fs::read_dir(dir) else { return };
        let now = SystemTime::now();
        for f in files.flatten() {
            let old =
                f.metadata().and_then(|m| m.modified()).is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d > KEEP));
            if old {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn modules_are_remembered_per_session_and_reader() {
        let dir = tempfile::tempdir().unwrap();
        let ids = |s: &Session, r: &str| {
            let mut v: Vec<String> = s.seen(r).into_iter().collect();
            v.sort();
            v
        };
        let mut s = Session::open(dir.path(), "abc-123").unwrap();
        assert!(s.seen(MAIN).is_empty());
        s.mark(MAIN, &["back/auth".into(), "back/db".into()]);
        s.mark(MAIN, &["back/auth".into()]);
        s.mark("agent-7", &["front/app".into()]);
        s.save().unwrap();

        let again = Session::open(dir.path(), "abc-123").unwrap();
        assert_eq!(ids(&again, MAIN), ["back/auth", "back/db"]);
        assert_eq!(ids(&again, "agent-7"), ["front/app"], "a subagent has its own context");
        assert!(Session::open(dir.path(), "other").unwrap().seen(MAIN).is_empty(), "another session starts clean");

        let mut again = again;
        again.forget(MAIN);
        again.save().unwrap();
        let after = Session::open(dir.path(), "abc-123").unwrap();
        assert!(after.seen(MAIN).is_empty() && !after.seen("agent-7").is_empty());
    }

    #[test]
    fn subagent_tasks_wait_for_their_agent_type_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let up = |f: &dyn Fn(&mut Session) -> Option<String>| Session::update_in(dir.path(), "s", |s| f(s)).unwrap();
        up(&|s| {
            s.stash_task("Explore", "find the billing webhooks");
            s.stash_task("general-purpose", "fix the login form");
            s.stash_task("Explore", "find the auth guards");
            None
        });
        assert_eq!(up(&|s| s.take_task("Plan")), None);
        assert_eq!(up(&|s| s.take_task("Explore")).as_deref(), Some("find the billing webhooks"));
        assert_eq!(up(&|s| s.take_task("Explore")).as_deref(), Some("find the auth guards"));
        assert_eq!(up(&|s| s.take_task("Explore")), None, "a task is delivered once");
        assert_eq!(up(&|s| s.take_task("general-purpose")).as_deref(), Some("fix the login form"));
        assert!(!dir.path().join("s.lock").exists(), "the lock is released");

        // A task nobody picked up expires; a lock left by a dead hook does not stop the next one.
        let old = json!({"tasks": [{"agent_type": "Explore", "prompt": "stale", "at": 1}]});
        std::fs::write(dir.path().join("s.json"), old.to_string()).unwrap();
        std::fs::write(dir.path().join("s.lock"), "").unwrap();
        assert_eq!(up(&|s| s.take_task("Explore")), None);
        assert!(Session::update_in(dir.path(), "../x", |_| ()).is_none());
    }

    #[test]
    fn a_module_doc_is_asked_for_once() {
        let dir = tempfile::tempdir().unwrap();
        let ask = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            Session::update_in(dir.path(), "d", |s| s.ask_docs(&ids, 2)).unwrap()
        };
        assert_eq!(ask(&["back/a", "back/b", "back/c"]), ["back/a", "back/b"], "capped");
        assert_eq!(ask(&["back/a", "back/b", "back/c"]), ["back/c"], "the rest comes next time");
        assert!(ask(&["back/a", "back/b", "back/c"]).is_empty(), "and then never again");
        let other: Vec<String> = vec!["back/a".into()];
        assert_eq!(Session::update_in(dir.path(), "d2", |s| s.ask_docs(&other, 2)).unwrap(), ["back/a"]);
    }

    #[test]
    fn parallel_hooks_do_not_lose_each_others_writes() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let dir = dir.path();
                scope.spawn(move || Session::update_in(dir, "p", |s| s.mark(MAIN, &[format!("back/m{i}")])));
            }
        });
        assert_eq!(Session::open(dir.path(), "p").unwrap().seen(MAIN).len(), 8);
    }

    #[test]
    fn bad_ids_and_broken_files_are_harmless() {
        let dir = tempfile::tempdir().unwrap();
        for id in ["", "../escape", "a/b", "a b", &"x".repeat(200)] {
            assert!(Session::open(dir.path(), id).is_none(), "{id:?}");
        }
        std::fs::write(dir.path().join("s1.json"), "{ not json").unwrap();
        let mut s = Session::open(dir.path(), "s1").unwrap();
        assert!(s.seen(MAIN).is_empty());
        s.mark(MAIN, &["a/b".into()]);
        s.save().unwrap();
        assert_eq!(Session::open(dir.path(), "s1").unwrap().seen(MAIN).len(), 1);
        Session::prune(dir.path());
        assert!(dir.path().join("s1.json").exists(), "fresh state is kept");

        assert_eq!(reader(&json!({"agent_id": "agent-1"})), "agent-1");
        assert_eq!(reader(&json!({"agent_id": ""})), MAIN);
        assert_eq!(reader(&json!({})), MAIN);
    }
}
