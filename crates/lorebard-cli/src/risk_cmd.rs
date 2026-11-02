//! `lore risk`: verified problems in the code, one `risks/<id>.md` each.

use crate::context;
use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use lorebard_core::model::{NewRisk, Risk, RiskFilter, RiskSeverity, RiskStatus};
use lorebard_core::{frontmatter, Workspace};
use std::io::Read;
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum RiskCmd {
    /// List risks: open first, then most severe
    List {
        /// Only this module (and its submodules)
        #[arg(short, long)]
        module: Option<String>,
        /// critical | high | medium | low
        #[arg(long)]
        severity: Option<RiskSeverity>,
        /// open | fixed | wontfix
        #[arg(long)]
        status: Option<RiskStatus>,
        #[arg(long)]
        json: bool,
    },
    /// Print one risk in full
    Show { id: String },
    /// Record a verified problem
    Add(AddArgs),
    /// Change the status of a risk
    Set {
        id: String,
        /// open | fixed | wontfix
        #[arg(long)]
        status: RiskStatus,
    },
}

#[derive(Args)]
pub struct AddArgs {
    #[arg(short, long)]
    title: String,
    /// critical | high | medium | low
    #[arg(short, long)]
    severity: RiskSeverity,
    /// Affected module ids (comma-separated)
    #[arg(short, long, value_delimiter = ',', required = true)]
    modules: Vec<String>,
    /// Where it is: `repo-dir/path:line` (comma-separated)
    #[arg(long, value_delimiter = ',')]
    files: Vec<String>,
    /// File name without `.md` (default: a slug of the title)
    #[arg(long)]
    id: Option<String>,
    /// The `## Проблема` section
    #[arg(long, default_value = "")]
    problem: String,
    /// The `## Как проявляется` section
    #[arg(long, default_value = "")]
    symptoms: String,
    /// The `## Что сделать` section
    #[arg(long, default_value = "")]
    fix: String,
    /// When it was found, YYYY-MM-DD (default: today)
    #[arg(long)]
    found: Option<chrono::NaiveDate>,
    /// Use this file as the full markdown body
    #[arg(long)]
    body_file: Option<PathBuf>,
    /// Read the full markdown body from stdin
    #[arg(long)]
    stdin: bool,
}

pub fn run(project: Option<&str>, cmd: RiskCmd) -> Result<()> {
    let ws = context::open(project)?;
    match cmd {
        RiskCmd::List { module, severity, status, json } => {
            let risks = ws.risks_filtered(&RiskFilter { module, severity, status })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&risks)?);
            } else {
                print!("{}", list_text(&risks));
            }
        }
        RiskCmd::Show { id } => print!("{}", show_text(&ws, &id)?),
        RiskCmd::Add(a) => {
            let body = if a.stdin {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                Some(s)
            } else {
                a.body_file.map(std::fs::read_to_string).transpose()?
            };
            let risk = ws.add_risk(NewRisk {
                id: a.id,
                title: a.title,
                severity: a.severity,
                modules: a.modules,
                files: a.files,
                problem: a.problem,
                symptoms: a.symptoms,
                fix: a.fix,
                found: a.found,
                body,
            })?;
            println!("recorded {} ({})", risk.file, risk.meta.id);
        }
        RiskCmd::Set { id, status } => {
            let risk = ws.set_risk_status(&id, status)?;
            println!("{} is now {} ({})", risk.meta.id, status.as_str(), risk.file);
        }
    }
    Ok(())
}

fn show_text(ws: &Workspace, id: &str) -> Result<String> {
    let r = ws.risk(id)?.with_context(|| format!("no risk `{id}`"))?;
    frontmatter::render(&r.meta, &r.body)
}

fn list_text(risks: &[Risk]) -> String {
    if risks.is_empty() {
        return "No risks found.\n".into();
    }
    let mut out = String::new();
    for r in risks {
        out += &format!(
            "{:<8} {:<7} {}  {}  [{}]\n",
            r.meta.severity.as_str(),
            r.meta.status.as_str(),
            r.meta.id,
            r.meta.title,
            r.meta.modules.join(", ")
        );
        for f in &r.meta.files {
            out += &format!("         {f}\n");
        }
    }
    out
}

/// The `lore_risks` MCP tool: one risk by id, or a list; open ones unless `status` says otherwise.
pub fn mcp(
    ws: &Workspace,
    id: Option<&str>,
    module: Option<&str>,
    severity: Option<&str>,
    status: Option<&str>,
) -> Result<String> {
    if let Some(id) = id {
        return show_text(ws, id);
    }
    let status = match status {
        Some("all") => None,
        Some(s) => Some(s.parse().map_err(anyhow::Error::msg)?),
        None => Some(RiskStatus::Open),
    };
    let severity = severity.map(|s| s.parse()).transpose().map_err(anyhow::Error::msg)?;
    Ok(list_text(&ws.risks_filtered(&RiskFilter { module: module.map(String::from), severity, status })?))
}
