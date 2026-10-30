//! Heuristic discovery of modules in a code repository: Cargo / npm workspaces
//! (with their internal dependencies), or top-level source folders as a fallback.

use crate::util::slugify;
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub paths: Vec<String>,
    pub depends_on: Vec<String>,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub stack: Vec<String>,
    pub candidates: Vec<Candidate>,
    /// Candidates dropped by the `MAX_CANDIDATES` cap.
    pub skipped: usize,
}

const NOISE: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "coverage",
    "vendor",
    "tmp",
    "public",
    "assets",
    "static",
    "docs",
    "test",
    "tests",
    "__tests__",
    "__pycache__",
    "migrations",
    "scripts",
    "bin",
    "obj",
];

const SOURCE_ROOTS: &[&str] = &[
    "src/modules",
    "src/features",
    "src/domains",
    "src/app",
    "app",
    "src",
    "lib",
    "internal",
    "pkg",
    "packages",
    "apps",
    "services",
    "modules",
];

/// Guards against scanning a folder of generated or vendored dirs; real module trees stay well below it.
const MAX_CANDIDATES: usize = 500;

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            !name.starts_with('.') && !NOISE.contains(&name.as_ref())
        })
        .collect();
    out.sort();
    out
}

fn expand(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = pattern.trim_start_matches("./").trim_end_matches('/');
    if let Some(prefix) = pattern.strip_suffix("/**").or_else(|| pattern.strip_suffix("/*")) {
        subdirs(&root.join(prefix))
    } else if pattern.contains('*') {
        vec![]
    } else {
        vec![root.join(pattern)].into_iter().filter(|p| p.is_dir()).collect()
    }
}

fn rel(path: &Path, root: &Path) -> String {
    crate::util::rel_slash(path, root)
}

fn module_id(repo: &str, dir: &Path) -> String {
    let name = slugify(&dir.file_name().unwrap().to_string_lossy());
    format!("{repo}/{}", if name.is_empty() { "root".into() } else { name })
}

pub fn detect_stack(path: &Path) -> Vec<String> {
    let mut stack = Vec::new();
    if path.join("Cargo.toml").is_file() {
        stack.push("rust".to_string());
    }
    if let Ok(text) = std::fs::read_to_string(path.join("package.json")) {
        stack.push(if path.join("tsconfig.json").is_file() { "typescript" } else { "node" }.to_string());
        for (dep, label) in [
            ("\"next\"", "next"),
            ("\"react\"", "react"),
            ("\"vue\"", "vue"),
            ("\"svelte\"", "svelte"),
            ("\"@nestjs/core\"", "nestjs"),
            ("\"express\"", "express"),
            ("\"@angular/core\"", "angular"),
        ] {
            if text.contains(dep) {
                stack.push(label.to_string());
            }
        }
    }
    for (file, label) in [
        ("go.mod", "go"),
        ("pyproject.toml", "python"),
        ("requirements.txt", "python"),
        ("composer.json", "php"),
        ("Gemfile", "ruby"),
        ("pom.xml", "java"),
        ("build.gradle", "jvm"),
        ("pubspec.yaml", "dart"),
    ] {
        if path.join(file).is_file() && !stack.iter().any(|s| s == label) {
            stack.push(label.to_string());
        }
    }
    stack
}

fn cargo_members(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) else { return vec![] };
    let Ok(value) = text.parse::<toml::Table>() else { return vec![] };
    let Some(members) = value.get("workspace").and_then(|w| w.get("members")).and_then(|m| m.as_array()) else {
        return vec![];
    };
    members
        .iter()
        .filter_map(|m| m.as_str())
        .flat_map(|m| expand(root, m))
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect()
}

fn cargo_path_deps(member: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(member.join("Cargo.toml")) else { return vec![] };
    let Ok(value) = text.parse::<toml::Table>() else { return vec![] };
    ["dependencies", "dev-dependencies", "build-dependencies"]
        .iter()
        .filter_map(|k| value.get(*k).and_then(|d| d.as_table()))
        .flat_map(|t| t.values())
        .filter_map(|d| d.get("path").and_then(|p| p.as_str()))
        .filter_map(|p| dunce::canonicalize(member.join(p)).ok())
        .collect()
}

fn npm_members(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else { return vec![] };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    let ws = json.get("workspaces");
    let list = ws.and_then(|w| w.as_array()).or_else(|| ws.and_then(|w| w.get("packages")).and_then(|p| p.as_array()));
    list.into_iter()
        .flatten()
        .filter_map(|m| m.as_str())
        .flat_map(|m| expand(root, m))
        .filter(|p| p.join("package.json").is_file())
        .collect()
}

fn npm_package(dir: &Path) -> Option<(String, Vec<String>)> {
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).ok()?).ok()?;
    let name = json.get("name")?.as_str()?.to_string();
    let deps = ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .filter_map(|k| json.get(*k).and_then(|d| d.as_object()))
        .flat_map(|o| o.keys().cloned())
        .collect();
    Some((name, deps))
}

pub fn scan_repo(repo: &str, path: &Path) -> Result<ScanResult> {
    let root = dunce::canonicalize(path)?;
    let mut result = ScanResult { stack: detect_stack(&root), candidates: vec![], skipped: 0 };

    let cargo = cargo_members(&root);
    if !cargo.is_empty() {
        let canon: Vec<PathBuf> = cargo.iter().filter_map(|m| dunce::canonicalize(m).ok()).collect();
        let ids: HashMap<&PathBuf, String> = canon.iter().map(|p| (p, module_id(repo, p))).collect();
        for member in &canon {
            let depends_on = cargo_path_deps(member).iter().filter_map(|d| ids.get(d).cloned()).collect();
            result.candidates.push(Candidate {
                id: ids[member].clone(),
                title: member.file_name().unwrap().to_string_lossy().into_owned(),
                paths: vec![rel(member, &root)],
                depends_on,
            });
        }
    }

    let npm = npm_members(&root);
    if !npm.is_empty() {
        let pkgs: Vec<(PathBuf, String, Vec<String>)> =
            npm.iter().filter_map(|d| npm_package(d).map(|(n, deps)| (d.clone(), n, deps))).collect();
        let by_name: HashMap<&str, String> = pkgs.iter().map(|(d, n, _)| (n.as_str(), module_id(repo, d))).collect();
        for (dir, name, deps) in &pkgs {
            result.candidates.push(Candidate {
                id: module_id(repo, dir),
                title: name.clone(),
                paths: vec![rel(dir, &root)],
                depends_on: deps.iter().filter_map(|d| by_name.get(d.as_str()).cloned()).collect(),
            });
        }
    }

    if result.candidates.is_empty() {
        let base = SOURCE_ROOTS.iter().map(|s| root.join(s)).find(|p| !subdirs(p).is_empty());
        let dirs = match &base {
            Some(b) => subdirs(b),
            None => subdirs(&root),
        };
        for dir in dirs {
            result.candidates.push(Candidate {
                id: module_id(repo, &dir),
                title: dir.file_name().unwrap().to_string_lossy().into_owned(),
                paths: vec![rel(&dir, &root)],
                depends_on: vec![],
            });
        }
        let folders: Vec<(String, String)> =
            result.candidates.iter().map(|c| (c.id.clone(), c.paths[0].clone())).collect();
        let mut deps = crate::imports::infer(&root, &folders);
        for c in &mut result.candidates {
            c.depends_on = deps.remove(&c.id).unwrap_or_default();
        }
    }

    let mut seen = std::collections::HashSet::new();
    result.candidates.retain(|c| seen.insert(c.id.clone()));
    result.skipped = result.candidates.len().saturating_sub(MAX_CANDIDATES);
    result.candidates.truncate(MAX_CANDIDATES);
    Ok(result)
}
