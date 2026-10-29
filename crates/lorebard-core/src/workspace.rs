use crate::config::{LocalConfig, Manifest, ProjectInfo, RepoSpec, LOCAL_FILE, MANIFEST};
use crate::frontmatter;
use crate::model::{Entry, EntryMeta, EntryPatch, Module, ModuleMeta, ModulePatch, NewEntry, SearchHit, ENTRY_KINDS};
use crate::util::{first_heading, normalize_module_id, rel_slash, slugify};
use anyhow::{bail, Context, Result};
use chrono::{SubsecRound, Utc};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// A context repository: `lore.toml` + `modules/` + `log/`.
pub struct Workspace {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub local: LocalConfig,
}

const README: &str = r#"# {name} — context

Knowledge base of the **{name}** project, maintained with `lore` by people and AI agents.

- `lore.toml` — project and its code repositories
- `modules/<repo>/<module>.md` — what each module does, its files and dependencies
- `log/YYYY/MM/*.md` — every fix / feature / decision: the request, the reason, the changes
- `decisions/` — longer architecture notes

Run `lore serve` to browse the module graph, `lore brief` to onboard an agent.
"#;

const AGENTS: &str = r#"# Instructions for AI agents

This repository is the knowledge base of the project, not its code.

- Read `lore brief` (or `lore brief --module <id>`) before working on the code repos.
- After each completed change in any code repo, record it with `lore log` (or the
  `lore_log_change` MCP tool): title, kind, modules, the user's request, the reason, the changes.
- When you learn how a module works, update its doc with `lore module set` / `lore_upsert_module`.
- Module ids are `<repo>/<name>`; `depends_on` may point to modules of other repos.
"#;

fn write_if_missing(path: &Path, content: &str) -> Result<()> {
    if !path.exists() {
        std::fs::write(path, content)?;
    }
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

fn score(hay: &str, terms: &[String]) -> Option<usize> {
    let hay = hay.to_lowercase();
    let mut total = 0;
    for t in terms {
        let c = hay.matches(t.as_str()).count();
        if c == 0 {
            return None;
        }
        total += c;
    }
    Some(total)
}

/// First matching line, preferring prose over headings.
fn snippet(body: &str, terms: &[String]) -> String {
    let matching: Vec<&str> = body
        .lines()
        .filter(|l| {
            let l = l.to_lowercase();
            terms.iter().any(|t| l.contains(t.as_str()))
        })
        .collect();
    matching
        .iter()
        .find(|l| !l.trim_start().starts_with('#'))
        .or(matching.first())
        .map(|l| truncate(l.trim(), 160))
        .unwrap_or_default()
}

fn normalize_kind(kind: &str) -> Result<String> {
    let kind = if kind.trim().is_empty() { "note".to_string() } else { kind.trim().to_lowercase() };
    if !ENTRY_KINDS.contains(&kind.as_str()) {
        bail!("unknown kind `{kind}`; expected one of: {}", ENTRY_KINDS.join(", "));
    }
    Ok(kind)
}

/// Body without a leading `# heading` line.
fn strip_h1(body: &str) -> &str {
    let b = body.trim_start();
    match b.strip_prefix("# ") {
        Some(rest) => rest.split_once('\n').map_or("", |(_, r)| r),
        None => b,
    }
}

fn md_files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("md"))
}

impl Workspace {
    pub fn find_upwards(start: &Path) -> Option<PathBuf> {
        start.ancestors().find(|d| d.join(MANIFEST).is_file()).map(Path::to_path_buf)
    }

    pub fn open(root: &Path) -> Result<Self> {
        let root = dunce::canonicalize(root).with_context(|| format!("no such directory: {}", root.display()))?;
        let mpath = root.join(MANIFEST);
        let text = std::fs::read_to_string(&mpath)
            .with_context(|| format!("{} not found — run `lore init` first", mpath.display()))?;
        let manifest: Manifest = toml::from_str(&text).with_context(|| format!("parse {}", mpath.display()))?;
        let lpath = root.join(LOCAL_FILE);
        let local = if lpath.is_file() {
            toml::from_str(&std::fs::read_to_string(&lpath)?).with_context(|| format!("parse {}", lpath.display()))?
        } else {
            LocalConfig::default()
        };
        Ok(Self { root, manifest, local })
    }

    pub fn init(root: &Path, name: &str, description: &str) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        if root.join(MANIFEST).exists() {
            bail!("{} already contains a lore project", root.display());
        }
        let manifest = Manifest {
            project: ProjectInfo { name: name.to_string(), description: description.to_string() },
            repos: vec![],
        };
        let ws = Self { root: dunce::canonicalize(root)?, manifest, local: LocalConfig::default() };
        for d in ["modules", "log", "decisions"] {
            std::fs::create_dir_all(ws.root.join(d))?;
            write_if_missing(&ws.root.join(d).join(".gitkeep"), "")?;
        }
        ws.save_manifest()?;
        write_if_missing(&ws.root.join(".gitignore"), ".lore/\n")?;
        write_if_missing(&ws.root.join("README.md"), &README.replace("{name}", name))?;
        write_if_missing(&ws.root.join("AGENTS.md"), AGENTS)?;
        Ok(ws)
    }

    pub fn name(&self) -> &str {
        &self.manifest.project.name
    }

    pub fn save_manifest(&self) -> Result<()> {
        std::fs::write(self.root.join(MANIFEST), toml::to_string_pretty(&self.manifest)?)?;
        Ok(())
    }

    pub fn save_local(&self) -> Result<()> {
        let path = self.root.join(LOCAL_FILE);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, toml::to_string_pretty(&self.local)?)?;
        Ok(())
    }

    // ---- repos ----------------------------------------------------------

    pub fn repo(&self, name: &str) -> Option<&RepoSpec> {
        self.manifest.repos.iter().find(|r| r.name == name)
    }

    /// Local checkout path of a repo on this machine, if configured.
    pub fn repo_path(&self, name: &str) -> Option<PathBuf> {
        self.local.paths.get(name).map(|p| if p.is_absolute() { p.clone() } else { self.root.join(p) })
    }

    pub fn add_repo(&mut self, mut spec: RepoSpec, path: Option<&Path>) -> Result<()> {
        spec.name = normalize_module_id(&spec.name)?;
        if spec.name.contains('/') {
            bail!("repo name must not contain `/`");
        }
        match self.manifest.repos.iter_mut().find(|r| r.name == spec.name) {
            Some(existing) => {
                if spec.url.is_some() {
                    existing.url = spec.url.clone();
                }
                if !spec.stack.is_empty() {
                    existing.stack = spec.stack.clone();
                }
                if !spec.description.is_empty() {
                    existing.description = spec.description.clone();
                }
            }
            None => self.manifest.repos.push(spec.clone()),
        }
        self.save_manifest()?;
        if let Some(p) = path {
            self.set_repo_path(&spec.name, p)?;
        }
        Ok(())
    }

    pub fn set_repo_path(&mut self, name: &str, path: &Path) -> Result<()> {
        if self.repo(name).is_none() {
            bail!("unknown repo `{name}` — add it with `lore repo add`");
        }
        let abs = dunce::canonicalize(path).with_context(|| format!("no such directory: {}", path.display()))?;
        self.local.paths.insert(name.to_string(), abs);
        self.save_local()
    }

    /// The linked repo whose local checkout contains `dir`.
    pub fn repo_for_dir(&self, dir: &Path) -> Option<String> {
        let dir = dunce::canonicalize(dir).ok()?;
        self.manifest
            .repos
            .iter()
            .filter_map(|r| Some((r.name.clone(), dunce::canonicalize(self.repo_path(&r.name)?).ok()?)))
            .filter(|(_, p)| dir.starts_with(p))
            .max_by_key(|(_, p)| p.components().count())
            .map(|(n, _)| n)
    }

    // ---- modules --------------------------------------------------------

    fn modules_dir(&self) -> PathBuf {
        self.root.join("modules")
    }

    pub fn module_file(&self, id: &str) -> PathBuf {
        let mut path = self.modules_dir();
        let segs: Vec<&str> = id.split('/').collect();
        for seg in &segs[..segs.len() - 1] {
            path.push(seg);
        }
        path.push(format!("{}.md", segs[segs.len() - 1]));
        path
    }

    fn infer_repo(&self, id: &str) -> Option<String> {
        let first = id.split('/').next()?;
        self.repo(first).map(|r| r.name.clone())
    }

    fn load_module(&self, path: &Path) -> Result<Module> {
        let text = std::fs::read_to_string(path)?;
        let (mut meta, body): (ModuleMeta, String) =
            frontmatter::parse(&text).with_context(|| path.display().to_string())?;
        let default_id = rel_slash(path, &self.modules_dir()).trim_end_matches(".md").to_lowercase();
        meta.id = normalize_module_id(&meta.id).unwrap_or(default_id);
        if meta.title.is_empty() {
            meta.title = first_heading(&body).unwrap_or_else(|| meta.id.rsplit('/').next().unwrap().to_string());
        }
        if meta.repo.is_none() {
            meta.repo = self.infer_repo(&meta.id);
        }
        Ok(Module { meta, body, file: rel_slash(path, &self.root) })
    }

    pub fn modules(&self) -> Result<Vec<Module>> {
        let mut out = Vec::new();
        for path in md_files(&self.modules_dir()) {
            match self.load_module(&path) {
                Ok(m) => out.push(m),
                Err(e) => eprintln!("lore: skipping {}: {e:#}", path.display()),
            }
        }
        out.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
        Ok(out)
    }

    pub fn module(&self, id: &str) -> Result<Option<Module>> {
        let id = normalize_module_id(id)?;
        let file = self.module_file(&id);
        if file.is_file() {
            return self.load_module(&file).map(Some);
        }
        Ok(self.modules()?.into_iter().find(|m| m.meta.id == id))
    }

    /// Creates or updates a module doc. Returns the module and whether it was created.
    pub fn upsert_module(&self, patch: ModulePatch) -> Result<(Module, bool)> {
        let id = normalize_module_id(&patch.id)?;
        let existing = self.module(&id)?;
        let created = existing.is_none();
        let (mut meta, mut body, path) = match existing {
            Some(m) => (m.meta, Some(m.body), self.root.join(&m.file)),
            None => (ModuleMeta { id: id.clone(), ..Default::default() }, None, self.module_file(&id)),
        };
        if let Some(v) = patch.title {
            meta.title = v;
        }
        if let Some(v) = patch.repo {
            meta.repo = Some(v).filter(|r| !r.is_empty());
        }
        if let Some(v) = patch.summary {
            meta.summary = v;
        }
        if let Some(v) = patch.paths {
            meta.paths = v;
        }
        if let Some(v) = patch.depends_on {
            // `--depends-on ""` clears the list.
            meta.depends_on =
                v.iter().filter(|d| !d.trim().is_empty()).map(|d| normalize_module_id(d)).collect::<Result<_>>()?;
            meta.depends_on.sort();
            meta.depends_on.dedup();
        }
        if let Some(v) = patch.tags {
            meta.tags = v;
        }
        if patch.body.is_some() {
            body = patch.body;
        }
        if meta.title.is_empty() {
            meta.title = id.rsplit('/').next().unwrap().to_string();
        }
        if meta.repo.is_none() {
            meta.repo = self.infer_repo(&id);
        }
        let body = body.unwrap_or_else(|| {
            format!(
                "# {}\n\n## Purpose\n\n_What this module is responsible for._\n\n## Key files\n\n## How it works\n\n## Gotchas\n",
                meta.title
            )
        });
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, frontmatter::render(&meta, &body)?)?;
        Ok((self.load_module(&path)?, created))
    }

    // ---- log entries ----------------------------------------------------

    fn log_dir(&self) -> PathBuf {
        self.root.join("log")
    }

    fn load_entry(&self, path: &Path) -> Result<Entry> {
        let text = std::fs::read_to_string(path)?;
        let (fm, body) = frontmatter::split(&text).context("missing frontmatter")?;
        let mut meta: EntryMeta = serde_yaml::from_str(fm).context("invalid frontmatter")?;
        if meta.id.is_empty() {
            meta.id = path.file_stem().unwrap().to_string_lossy().into_owned();
        }
        Ok(Entry { meta, body: body.trim_start().to_string(), file: rel_slash(path, &self.root) })
    }

    /// All entries, newest first.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        for path in md_files(&self.log_dir()) {
            match self.load_entry(&path) {
                Ok(e) => out.push(e),
                Err(e) => eprintln!("lore: skipping {}: {e:#}", path.display()),
            }
        }
        // Tie-break on id so equal timestamps sort the same on every filesystem.
        out.sort_by(|a, b| b.meta.date.cmp(&a.meta.date).then_with(|| b.meta.id.cmp(&a.meta.id)));
        Ok(out)
    }

    /// Entries touching a module or any of its sub-modules, newest first.
    pub fn entries_for(&self, module: &str) -> Result<Vec<Entry>> {
        let id = normalize_module_id(module)?;
        let prefix = format!("{id}/");
        Ok(self
            .entries()?
            .into_iter()
            .filter(|e| e.meta.modules.iter().any(|m| *m == id || m.starts_with(&prefix)))
            .collect())
    }

    pub fn add_entry(&self, new: NewEntry) -> Result<Entry> {
        let title = new.title.trim();
        if title.is_empty() {
            bail!("entry title is required");
        }
        let kind = normalize_kind(&new.kind)?;
        let modules = new.modules.iter().map(|m| normalize_module_id(m)).collect::<Result<Vec<_>>>()?;

        let now = new.date.unwrap_or_else(Utc::now).trunc_subsecs(0);
        let dir = self.log_dir().join(now.format("%Y").to_string()).join(now.format("%m").to_string());
        std::fs::create_dir_all(&dir)?;
        let slug = Some(slugify(title)).filter(|s| !s.is_empty()).unwrap_or_else(|| "entry".into());
        let base = format!("{}-{slug}", now.format("%Y-%m-%d-%H%M"));
        let mut id = base.clone();
        let mut n = 2;
        while dir.join(format!("{id}.md")).exists() {
            id = format!("{base}-{n}");
            n += 1;
        }

        let meta = EntryMeta {
            id: id.clone(),
            date: now,
            kind,
            title: title.to_string(),
            modules,
            agent: new.agent.clone().filter(|s| !s.is_empty()),
            author: new.author.clone().filter(|s| !s.is_empty()),
            commits: new.commits.clone(),
            tags: new.tags.clone(),
        };
        let body = format!("# {title}\n\n{}", new.render_body());
        let path = dir.join(format!("{id}.md"));
        std::fs::write(&path, frontmatter::render(&meta, &body)?)?;
        Ok(Entry { meta, body, file: rel_slash(&path, &self.root) })
    }

    /// The entry with this id (ids are looked up, never used as paths).
    pub fn entry(&self, id: &str) -> Result<Option<Entry>> {
        Ok(self.entries()?.into_iter().find(|e| e.meta.id == id))
    }

    /// Edits an entry in place, keeping its id, date and file.
    pub fn update_entry(&self, id: &str, patch: EntryPatch) -> Result<Entry> {
        let Entry { mut meta, body, file } = self.entry(id)?.with_context(|| format!("no entry `{id}`"))?;
        if let Some(v) = patch.title {
            let v = v.trim();
            if v.is_empty() {
                bail!("entry title is required");
            }
            meta.title = v.to_string();
        }
        if let Some(v) = patch.kind {
            meta.kind = normalize_kind(&v)?;
        }
        if let Some(v) = patch.modules {
            meta.modules =
                v.iter().filter(|m| !m.trim().is_empty()).map(|m| normalize_module_id(m)).collect::<Result<_>>()?;
        }
        if let Some(v) = patch.tags {
            meta.tags = v.into_iter().filter(|t| !t.trim().is_empty()).collect();
        }
        if let Some(v) = patch.commits {
            meta.commits = v.into_iter().filter(|c| !c.trim().is_empty()).collect();
        }
        let rest = patch.body.unwrap_or_else(|| strip_h1(&body).to_string());
        let body = format!("# {}\n\n{}\n", meta.title, strip_h1(&rest).trim());
        let path = self.root.join(&file);
        std::fs::write(&path, frontmatter::render(&meta, &body)?)?;
        Ok(Entry { meta, body, file })
    }

    pub fn delete_entry(&self, id: &str) -> Result<Entry> {
        let entry = self.entry(id)?.with_context(|| format!("no entry `{id}`"))?;
        std::fs::remove_file(self.root.join(&entry.file))?;
        Ok(entry)
    }

    // ---- search ---------------------------------------------------------

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
        if terms.is_empty() {
            return Ok(vec![]);
        }
        let mut hits = Vec::new();
        for m in self.modules()? {
            let hay = format!("{} {} {} {} {}", m.meta.id, m.meta.title, m.meta.summary, m.meta.tags.join(" "), m.body);
            if let Some(s) = score(&hay, &terms) {
                hits.push(SearchHit {
                    kind: "module",
                    snippet: snippet(&format!("{}\n{}", m.meta.summary, m.body), &terms),
                    id: m.meta.id,
                    title: m.meta.title,
                    score: s + 3,
                });
            }
        }
        for e in self.entries()? {
            let hay = format!("{} {} {} {}", e.meta.title, e.meta.modules.join(" "), e.meta.tags.join(" "), e.body);
            if let Some(s) = score(&hay, &terms) {
                hits.push(SearchHit {
                    kind: "entry",
                    snippet: snippet(&e.body, &terms),
                    id: e.meta.id,
                    title: e.meta.title,
                    score: s,
                });
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(limit);
        Ok(hits)
    }
}
