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

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    /// reader ([`MAIN`] or an agent id) -> ids of the modules it was told about
    #[serde(default)]
    delivered: BTreeMap<String, BTreeSet<String>>,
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
