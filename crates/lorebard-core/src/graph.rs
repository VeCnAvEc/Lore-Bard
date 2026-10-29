use crate::Workspace;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Serialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Serialize)]
pub struct Node {
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    pub summary: String,
    pub tags: Vec<String>,
    /// Number of log entries touching this module.
    pub entries: usize,
    pub last_change: Option<DateTime<Utc>>,
    /// Referenced in `depends_on` but has no doc yet.
    pub missing: bool,
    /// Code under the module's `paths` changed after its doc was updated.
    pub stale: bool,
    pub stale_commits: usize,
}

#[derive(Debug, Serialize)]
pub struct Edge {
    pub source: String,
    pub target: String,
}

pub fn build(ws: &Workspace) -> Result<Graph> {
    let modules = ws.modules()?;
    let mut stats: HashMap<String, (usize, Option<DateTime<Utc>>)> = HashMap::new();
    for e in ws.entries()? {
        for m in &e.meta.modules {
            let s = stats.entry(m.clone()).or_default();
            s.0 += 1;
            s.1 = s.1.max(Some(e.meta.date));
        }
    }

    let known: BTreeSet<&str> = modules.iter().map(|m| m.meta.id.as_str()).collect();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut edges = Vec::new();
    for m in &modules {
        for dep in &m.meta.depends_on {
            if !known.contains(dep.as_str()) {
                missing.insert(dep.clone());
            }
            edges.push(Edge { source: m.meta.id.clone(), target: dep.clone() });
        }
    }

    let fresh = crate::stale::check(ws, &modules);
    let mut nodes: Vec<Node> = modules
        .iter()
        .map(|m| {
            let (entries, last_change) = stats.get(&m.meta.id).copied().unwrap_or_default();
            Node {
                id: m.meta.id.clone(),
                title: m.meta.title.clone(),
                repo: m.meta.repo.clone(),
                summary: m.meta.summary.clone(),
                tags: m.meta.tags.clone(),
                entries,
                last_change,
                missing: false,
                stale: fresh.get(&m.meta.id).is_some_and(|s| s.is_stale()),
                stale_commits: fresh.get(&m.meta.id).map_or(0, |s| s.commits.len()),
            }
        })
        .collect();
    for id in missing {
        let repo = id.split('/').next().filter(|r| ws.repo(r).is_some()).map(String::from);
        let (entries, last_change) = stats.get(&id).copied().unwrap_or_default();
        nodes.push(Node {
            title: id.rsplit('/').next().unwrap().to_string(),
            id,
            repo,
            summary: String::new(),
            tags: vec![],
            entries,
            last_change,
            missing: true,
            stale: false,
            stale_commits: 0,
        });
    }
    Ok(Graph { nodes, edges })
}
