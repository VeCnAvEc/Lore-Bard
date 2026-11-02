use anyhow::{bail, Result};
use std::path::Path;

pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.chars().take(60).collect();
    out.trim_end_matches('-').to_string()
}

/// Module ids look like `back/auth` or `front/pages/settings`.
pub fn normalize_module_id(id: &str) -> Result<String> {
    let id = id.trim().replace('\\', "/").trim_matches('/').to_lowercase();
    if id.is_empty() {
        bail!("module id is empty");
    }
    for seg in id.split('/') {
        let ok = !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if !ok {
            bail!("invalid module id `{id}`: use segments of [a-z0-9-_.] separated by `/`");
        }
    }
    Ok(id)
}

pub fn rel_slash(path: &Path, base: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// `s` limited to `max` chars, with an ellipsis when it had to be cut.
pub fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max.saturating_sub(1)) {
        Some((cut, _)) if s.chars().count() > max => format!("{}…", s[..cut].trim_end()),
        _ => s.to_string(),
    }
}

pub fn first_heading(body: &str) -> Option<String> {
    body.lines().find_map(|l| l.strip_prefix("# ")).map(|s| s.trim().to_string())
}
