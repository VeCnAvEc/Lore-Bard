//! Core of lore: a git-backed, markdown knowledge base that keeps the context
//! of a multi-repo application for AI agents.

pub mod brief;
pub mod config;
pub mod frontmatter;
pub mod gitlog;
pub mod graph;
pub mod health;
pub mod ingest;
pub mod model;
pub mod registry;
pub mod scan;
pub mod stale;
pub mod util;
pub mod workspace;

pub use workspace::Workspace;
