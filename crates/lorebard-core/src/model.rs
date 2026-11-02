use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const ENTRY_KINDS: &[&str] = &["fix", "feature", "refactor", "decision", "incident", "note"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleMeta {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Paths inside the repo that this module covers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Ids of modules this one depends on (may cross repos, e.g. front/api -> back/http).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// When the doc was last updated (set by `upsert_module`; `2026-10-29` or RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_date")]
    pub updated: Option<DateTime<Utc>>,
}

/// Accepts RFC 3339 or a bare `YYYY-MM-DD` date; unparsable values are ignored.
fn lenient_date<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
    let s: Option<String> = Option::deserialize(d)?;
    Ok(s.and_then(|s| {
        let s = s.trim();
        DateTime::parse_from_rfc3339(s).map(|d| d.with_timezone(&Utc)).ok().or_else(|| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc())
        })
    }))
}

/// Partial update of a module: `None` fields are left untouched.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModulePatch {
    pub id: String,
    pub title: Option<String>,
    pub repo: Option<String>,
    pub summary: Option<String>,
    pub paths: Option<Vec<String>>,
    pub depends_on: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Module {
    #[serde(flatten)]
    pub meta: ModuleMeta,
    pub body: String,
    /// Path relative to the context root.
    pub file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryMeta {
    pub id: String,
    pub date: DateTime<Utc>,
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A log entry: one fix / feature / decision with its request and reason.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    #[serde(flatten)]
    pub meta: EntryMeta,
    pub body: String,
    pub file: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewEntry {
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub modules: Vec<String>,
    /// What was asked (the user's prompt / task).
    #[serde(default)]
    pub request: String,
    /// Why it happened / root cause / motivation.
    #[serde(default)]
    pub reason: String,
    /// What the agent answered / decided, in short.
    #[serde(default)]
    pub response: String,
    /// What was changed and where.
    #[serde(default)]
    pub changes: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub commits: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// When the change happened (default: now). Used to backfill history from git.
    #[serde(default)]
    pub date: Option<DateTime<Utc>>,
    /// Full markdown body; overrides request/reason/changes/notes when set.
    #[serde(default)]
    pub body: Option<String>,
}

impl NewEntry {
    pub fn render_body(&self) -> String {
        if let Some(body) = self.body.as_deref().filter(|b| !b.trim().is_empty()) {
            return body.trim().to_string() + "\n";
        }
        let mut out = String::new();
        for (heading, text) in [
            ("Request", &self.request),
            ("Reason", &self.reason),
            ("Response", &self.response),
            ("Changes", &self.changes),
            ("Notes", &self.notes),
        ] {
            if !text.trim().is_empty() {
                out.push_str(&format!("## {heading}\n\n{}\n\n", text.trim()));
            }
        }
        out
    }
}

/// Edit of an existing entry: `None` fields are left untouched; id, date and file stay.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EntryPatch {
    pub title: Option<String>,
    pub kind: Option<String>,
    pub modules: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub commits: Option<Vec<String>>,
    /// Markdown body without the `# title` heading (it is regenerated from the title).
    pub body: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub snippet: String,
    pub score: usize,
}

pub const RISK_SEVERITIES: &[&str] = &["critical", "high", "medium", "low"];
pub const RISK_STATUSES: &[&str] = &["open", "fixed", "wontfix"];

/// Ordered most severe first, so sorting puts critical on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskSeverity {
    Critical,
    High,
    Medium,
    Low,
}

impl RiskSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

impl std::str::FromStr for RiskSeverity {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_lowercase().as_str() {
            "critical" => Ok(Self::Critical),
            "high" => Ok(Self::High),
            "medium" => Ok(Self::Medium),
            "low" => Ok(Self::Low),
            _ => Err(format!("unknown severity `{s}`; expected one of: {}", RISK_SEVERITIES.join(", "))),
        }
    }
}

/// Ordered so that sorting puts open risks first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskStatus {
    Open,
    Fixed,
    Wontfix,
}

impl RiskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fixed => "fixed",
            Self::Wontfix => "wontfix",
        }
    }
}

impl std::str::FromStr for RiskStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_lowercase().as_str() {
            "open" => Ok(Self::Open),
            "fixed" => Ok(Self::Fixed),
            "wontfix" => Ok(Self::Wontfix),
            _ => Err(format!("unknown status `{s}`; expected one of: {}", RISK_STATUSES.join(", "))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskMeta {
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub severity: RiskSeverity,
    pub status: RiskStatus,
    #[serde(default)]
    pub modules: Vec<String>,
    /// `repo-dir/path:line`, e.g. `nectra_back/src/auth/auth.service.ts:42`.
    #[serde(default)]
    pub files: Vec<String>,
    pub found: chrono::NaiveDate,
}

/// One item of `files`, resolved against the checkouts linked on this machine.
#[derive(Debug, Clone, Serialize)]
pub struct RiskLocation {
    /// The item as written.
    pub spec: String,
    pub repo: Option<String>,
    /// Path without the leading repo dir (the whole path when no repo matched).
    pub path: String,
    pub line: Option<u32>,
    /// Absolute path, when the repo's checkout is known here.
    pub abs: Option<String>,
}

/// A verified problem in the code. Lives in `risks/<id>.md`.
#[derive(Debug, Clone, Serialize)]
pub struct Risk {
    #[serde(flatten)]
    pub meta: RiskMeta,
    pub body: String,
    pub file: String,
    pub locations: Vec<RiskLocation>,
}

impl Risk {
    pub fn is_open(&self) -> bool {
        self.meta.status == RiskStatus::Open
    }

    /// True when the risk is on this module or one of its sub-modules.
    pub fn touches(&self, module: &str) -> bool {
        let prefix = format!("{module}/");
        self.meta.modules.iter().any(|m| m == module || m.starts_with(&prefix))
    }

    /// One markdown list line for briefs: severity, title, first file, id.
    pub fn line(&self) -> String {
        let title = self.meta.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut s = format!("- **{}** {title}", self.meta.severity.as_str());
        if let Some(f) = self.meta.files.first() {
            s += &format!(" · `{f}`");
            if self.meta.files.len() > 1 {
                s += &format!(" +{}", self.meta.files.len() - 1);
            }
        }
        s + &format!(" · `{}`\n", self.meta.id)
    }
}

#[derive(Debug, Clone, Default)]
pub struct RiskFilter {
    pub module: Option<String>,
    pub severity: Option<RiskSeverity>,
    pub status: Option<RiskStatus>,
}

impl RiskFilter {
    pub fn matches(&self, r: &Risk) -> bool {
        self.module.as_deref().is_none_or(|m| r.touches(m))
            && self.severity.is_none_or(|s| r.meta.severity == s)
            && self.status.is_none_or(|s| r.meta.status == s)
    }
}

#[derive(Debug, Clone)]
pub struct NewRisk {
    /// Default: a slug of the title.
    pub id: Option<String>,
    pub title: String,
    pub severity: RiskSeverity,
    pub modules: Vec<String>,
    pub files: Vec<String>,
    /// `## Проблема`
    pub problem: String,
    /// `## Как проявляется`
    pub symptoms: String,
    /// `## Что сделать`
    pub fix: String,
    /// Default: today.
    pub found: Option<chrono::NaiveDate>,
    /// Full markdown body; overrides problem/symptoms/fix when set.
    pub body: Option<String>,
}

impl NewRisk {
    pub fn render_body(&self) -> String {
        if let Some(body) = self.body.as_deref().filter(|b| !b.trim().is_empty()) {
            return body.trim().to_string() + "\n";
        }
        let sections = [("Проблема", &self.problem), ("Как проявляется", &self.symptoms), ("Что сделать", &self.fix)];
        let text: String = sections.iter().map(|(h, t)| format!("## {h}\n\n{}\n\n", t.trim())).collect();
        text.trim_end().to_string() + "\n"
    }
}
