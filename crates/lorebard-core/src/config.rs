use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const MANIFEST: &str = "lore.toml";
pub const LOCAL_FILE: &str = ".lore/local.toml";

/// `lore.toml` — shared, committed description of the project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub project: ProjectInfo,
    #[serde(default)]
    pub repos: Vec<RepoSpec>,
    #[serde(default, skip_serializing_if = "SyncConfig::is_default")]
    pub sync: SyncConfig,
}

/// `[sync]` of `lore.toml`: how the context repo is shared, for everyone on the project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Commit and push the context repo after every recorded entry (`lore log`, `lore_log_change`).
    #[serde(default)]
    pub on_log: bool,
}

impl SyncConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// `[sync]` of `.lore/local.toml`: this machine's answer, which wins over `lore.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalSync {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_log: Option<bool>,
}

impl LocalSync {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// A code repository that belongs to the project (back, front, admin, ...).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stack: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// `.lore/local.toml` — machine-specific settings, never committed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalConfig {
    /// repo name -> checkout path on this machine
    #[serde(default)]
    pub paths: BTreeMap<String, PathBuf>,
    #[serde(default, skip_serializing_if = "LocalSync::is_default")]
    pub sync: LocalSync,
}
