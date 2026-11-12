//! Core of lore: a git-backed, markdown knowledge base that keeps the context
//! of a multi-repo application for AI agents.

pub mod apilinks;
pub mod apiparams;
pub mod brief;
pub mod config;
pub mod coverage;
pub mod deadcode;
pub mod deadnpm;
pub mod deadpy;
pub mod digest;
pub mod focus;
pub mod frontmatter;
pub mod gitlog;
pub mod graph;
pub mod health;
pub mod impact;
pub mod imports;
pub mod ingest;
pub mod layout;
pub mod model;
pub mod push;
pub mod refresh;
pub mod registry;
pub mod scan;
pub mod search;
pub mod stale;
pub mod stats;
pub mod usage;
pub mod util;
pub mod workspace;

pub use workspace::Workspace;
