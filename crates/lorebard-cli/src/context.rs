use anyhow::{bail, Result};
use lorebard_core::registry::Registry;
use lorebard_core::Workspace;
use std::path::{Path, PathBuf};

/// Resolves which context repo to use, in order:
/// `--project` (registry name or path) > `LORE_ROOT` > a `lore.toml` above cwd >
/// a registered project whose linked repo contains cwd.
pub fn resolve_root(project: Option<&str>) -> Result<PathBuf> {
    if let Some(p) = project {
        if let Some(found) = Registry::load()?.by_name(p) {
            return Ok(found.root.clone());
        }
        let path = Path::new(p);
        if path.join(lorebard_core::config::MANIFEST).is_file() {
            return Ok(path.to_path_buf());
        }
        bail!("unknown project `{p}` — not in the registry (`lore projects`) and not a context repo path");
    }
    if let Ok(root) = std::env::var("LORE_ROOT") {
        return Ok(PathBuf::from(root));
    }
    let cwd = std::env::current_dir()?;
    if let Some(root) = Workspace::find_upwards(&cwd) {
        return Ok(root);
    }
    if let Some(root) = Registry::load()?.find_by_cwd(&cwd) {
        return Ok(root);
    }
    bail!(
        "no lore project for {} — run inside a context repo, pass --project <name>, \
         or link this repo with `lore repo add <name> --path .`",
        cwd.display()
    )
}

pub fn open(project: Option<&str>) -> Result<Workspace> {
    Workspace::open(&resolve_root(project)?)
}

/// `git config user.name`, used as the default author of entries.
pub fn git_user(dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git").args(["config", "user.name"]).current_dir(dir).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}
