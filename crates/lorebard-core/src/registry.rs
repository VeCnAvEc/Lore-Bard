//! `~/.lore/registry.toml` — the projects known on this machine, so the CLI and
//! MCP server can find the right context from inside any linked code repo.
//! The directory can be overridden with `LORE_HOME` (`<LORE_HOME>/registry.toml`).

use crate::Workspace;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRef {
    pub name: String,
    pub root: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub projects: Vec<ProjectRef>,
}

/// Machine-local lore directory: `$LORE_HOME`, by default `~/.lore`. Holds the registry and
/// the per-session state of the hooks — nothing that belongs in a context repo.
pub fn home_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("LORE_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::home_dir().context("cannot determine home directory")?.join(".lore"))
}

fn registry_path() -> Result<PathBuf> {
    Ok(home_dir()?.join("registry.toml"))
}

impl Registry {
    pub fn load() -> Result<Self> {
        let path = registry_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        let path = registry_path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn register(name: &str, root: &Path) -> Result<()> {
        let mut reg = Self::load()?;
        let root = dunce::canonicalize(root)?;
        reg.projects.retain(|p| p.name != name && p.root != root);
        reg.projects.push(ProjectRef { name: name.to_string(), root });
        reg.projects.sort_by(|a, b| a.name.cmp(&b.name));
        reg.save()
    }

    pub fn by_name(&self, name: &str) -> Option<&ProjectRef> {
        self.projects.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Finds the project whose context root or one of whose linked repos contains `cwd`.
    /// Falls back to the project whose linked repos live *inside* `cwd` (e.g. the root of a monorepo
    /// whose subfolders are linked), but only when exactly one project matches.
    ///
    /// Inside a linked git worktree of a linked repo, the project of that repo is found too.
    pub fn find_by_cwd(&self, cwd: &Path) -> Option<PathBuf> {
        let cwd = dunce::canonicalize(cwd).ok()?;
        let (inside, around) = self.match_dir(&cwd);
        inside
            .or_else(|| self.match_dir(&crate::gitlog::Worktree::of(&cwd)?.dir_in_main()).0)
            .or_else(|| (around.len() == 1).then(|| around[0].clone()))
    }

    /// (project whose root or linked repo contains `cwd`, projects with linked repos inside `cwd`).
    fn match_dir(&self, cwd: &Path) -> (Option<PathBuf>, Vec<PathBuf>) {
        let mut best: Option<(usize, PathBuf)> = None;
        let mut containing: Vec<PathBuf> = Vec::new();
        for p in &self.projects {
            let Ok(ws) = Workspace::open(&p.root) else { continue };
            let mut candidates = vec![ws.root.clone()];
            candidates.extend(ws.manifest.repos.iter().filter_map(|r| ws.repo_path(&r.name)));
            for c in candidates {
                let Ok(c) = dunce::canonicalize(&c) else { continue };
                let depth = c.components().count();
                if cwd.starts_with(&c) && best.as_ref().is_none_or(|(d, _)| depth > *d) {
                    best = Some((depth, ws.root.clone()));
                }
                if c.starts_with(cwd) && c != cwd && !containing.contains(&ws.root) {
                    containing.push(ws.root.clone());
                }
            }
        }
        (best.map(|(_, root)| root), containing)
    }
}
