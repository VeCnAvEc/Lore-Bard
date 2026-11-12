use crate::config::{LocalConfig, Manifest, ProjectInfo, RepoSpec, LOCAL_FILE, MANIFEST};
use crate::frontmatter;
use crate::model::{
    Entry, EntryMeta, EntryPatch, Module, ModuleMeta, ModulePatch, NewEntry, NewRisk, Risk, RiskFilter, RiskLocation,
    RiskMeta, RiskStatus, SearchHit, ENTRY_KINDS,
};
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
- `risks/<id>.md` — verified problems in the code, shown to agents in focused briefs

Run `lore serve` to browse the module graph, `lore brief` to onboard an agent.
"#;

const AGENTS: &str = r#"# Instructions for AI agents

This repository is the knowledge base of the project, not its code.

- Read `lore brief` (or `lore brief --module <id>`) before working on the code repos.
- After each completed change in any code repo, record it with `lore log` (or the
  `lore_log_change` MCP tool): title, kind, modules, the user's request, the reason, the changes.
- When you learn how a module works, update its doc with `lore module set` / `lore_upsert_module`.
- Module ids are `<repo>/<name>`; `depends_on` may point to modules of other repos.
- Record a verified problem with `lore risk add`; after fixing one, `lore risk set <id> --status fixed`.
"#;

fn write_if_missing(path: &Path, content: &str) -> Result<()> {
    if !path.exists() {
        std::fs::write(path, content)?;
    }
    Ok(())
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

/// `text` with the value of the frontmatter's top-level `status:` key replaced.
fn replace_status(text: &str, status: RiskStatus) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n');
    out.push_str(lines.next()?);
    let mut done = false;
    for line in lines.by_ref() {
        if line.trim_end() == "---" {
            out.push_str(line);
            break;
        }
        match line.strip_prefix("status:").filter(|_| !done) {
            Some(rest) => {
                let value = rest.trim_start();
                let gap = &rest[..rest.len() - value.len()];
                let tail = value.find(char::is_whitespace).map_or("", |i| &value[i..]);
                let gap = if gap.is_empty() { " " } else { gap };
                out.push_str(&format!("status:{gap}{}{tail}", status.as_str()));
                done = true;
            }
            None => out.push_str(line),
        }
    }
    out.extend(lines);
    done.then_some(out)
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
            sync: Default::default(),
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

    /// Whether a recorded entry is committed and pushed right away: `[sync] on_log` of
    /// `.lore/local.toml` if set, else of `lore.toml`. Off by default.
    pub fn sync_on_log(&self) -> bool {
        self.local.sync.on_log.unwrap_or(self.manifest.sync.on_log)
    }

    /// Turns sync-on-log on or off: for the project (`lore.toml`) or for this machine only.
    pub fn set_sync_on_log(&mut self, on: bool, local: bool) -> Result<()> {
        if local {
            self.local.sync.on_log = Some(on);
            self.save_local()
        } else {
            self.manifest.sync.on_log = on;
            self.save_manifest()
        }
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
        self.checkout_for_dir(dir).map(|(name, _)| name)
    }

    /// The linked repo `dir` belongs to, and the checkout of it that `dir` is in: the linked path,
    /// or its counterpart when `dir` is inside a linked git worktree of that repo.
    pub fn checkout_for_dir(&self, dir: &Path) -> Option<(String, PathBuf)> {
        let dir = dunce::canonicalize(dir).ok()?;
        let repos: Vec<(String, PathBuf)> = self
            .manifest
            .repos
            .iter()
            .filter_map(|r| Some((r.name.clone(), dunce::canonicalize(self.repo_path(&r.name)?).ok()?)))
            .collect();
        let containing = |d: &Path| {
            repos.iter().filter(|(_, p)| d.starts_with(p)).max_by_key(|(_, p)| p.components().count()).cloned()
        };
        containing(&dir).or_else(|| {
            let wt = crate::gitlog::Worktree::of(&dir)?;
            let (name, path) = containing(&wt.dir_in_main())?;
            Some((name, wt.counterpart(&path)?))
        })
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

    pub fn load_module(&self, path: &Path) -> Result<Module> {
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
        meta.updated = Some(Utc::now().trunc_subsecs(0));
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

    pub fn load_entry(&self, path: &Path) -> Result<Entry> {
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

    // ---- risks ----------------------------------------------------------

    fn risks_dir(&self) -> PathBuf {
        self.root.join("risks")
    }

    /// Risk files, without the `README.md` describing the format. No `risks/` dir means none.
    pub fn risk_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = md_files(&self.risks_dir())
            .filter(|p| !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("readme.md")))
            .collect();
        files.sort();
        files
    }

    pub fn load_risk(&self, path: &Path) -> Result<Risk> {
        let text = std::fs::read_to_string(path)?;
        let (fm, body) = frontmatter::split(&text).context("missing frontmatter")?;
        let mut meta: RiskMeta = serde_yaml::from_str(fm).context("invalid frontmatter")?;
        if meta.title.trim().is_empty() {
            bail!("invalid frontmatter: title is empty");
        }
        if meta.id.is_empty() {
            meta.id = path.file_stem().unwrap().to_string_lossy().into_owned();
        }
        let locations = meta.files.iter().map(|f| self.locate(f)).collect();
        Ok(Risk { meta, body: body.trim_start().to_string(), file: rel_slash(path, &self.root), locations })
    }

    /// Resolves `repo-dir/path:line`. The leading segment is the checkout's directory name
    /// (`nectra_back`) or the repo name (`back`).
    fn locate(&self, spec: &str) -> RiskLocation {
        let spec = spec.trim();
        // `path:109` or `path:109-120`; a bare `C:/x` has no numeric suffix and stays whole.
        let (path, line) = match spec.rsplit_once(':') {
            Some((p, l)) => match l.split('-').next().unwrap_or(l).parse::<u32>() {
                Ok(n) => (p, Some(n)),
                Err(_) => (spec, None),
            },
            None => (spec, None),
        };
        let path = path.replace('\\', "/");
        let (head, rest) = path.split_once('/').unwrap_or(("", &path));
        let dir_name = |name: &str| {
            let dir = self.repo_path(name)?;
            Some(dir.file_name()?.to_string_lossy().into_owned())
        };
        let repos = &self.manifest.repos;
        let repo = repos
            .iter()
            .find(|r| dir_name(&r.name).is_some_and(|d| d.eq_ignore_ascii_case(head)))
            .or_else(|| repos.iter().find(|r| r.name == head));
        let Some(repo) = repo else {
            return RiskLocation { spec: spec.to_string(), repo: None, path: path.clone(), line, abs: None };
        };
        let abs = self
            .repo_path(&repo.name)
            .filter(|_| !rest.split('/').any(|s| s == ".."))
            .map(|dir| dir.join(rest).to_string_lossy().replace('\\', "/"));
        RiskLocation { spec: spec.to_string(), repo: Some(repo.name.clone()), path: rest.to_string(), line, abs }
    }

    /// All risks: open first, then most severe, then newest.
    pub fn risks(&self) -> Result<Vec<Risk>> {
        let mut out = Vec::new();
        for path in self.risk_files() {
            match self.load_risk(&path) {
                Ok(r) => out.push(r),
                Err(e) => eprintln!("lore: skipping {}: {e:#}", path.display()),
            }
        }
        out.sort_by(|a, b| {
            let key = |r: &'_ Risk| (r.meta.status, r.meta.severity);
            key(a).cmp(&key(b)).then_with(|| b.meta.found.cmp(&a.meta.found)).then_with(|| a.meta.id.cmp(&b.meta.id))
        });
        Ok(out)
    }

    pub fn risks_filtered(&self, filter: &RiskFilter) -> Result<Vec<Risk>> {
        let module = filter.module.as_deref().map(normalize_module_id).transpose()?;
        let filter = RiskFilter { module, ..filter.clone() };
        Ok(self.risks()?.into_iter().filter(|r| filter.matches(r)).collect())
    }

    /// The risk with this id (ids are looked up, never used as paths).
    pub fn risk(&self, id: &str) -> Result<Option<Risk>> {
        Ok(self.risks()?.into_iter().find(|r| r.meta.id == id))
    }

    pub fn add_risk(&self, new: NewRisk) -> Result<Risk> {
        let title = new.title.trim();
        if title.is_empty() {
            bail!("risk title is required");
        }
        let mut modules = Vec::new();
        for m in new.modules.iter().filter(|m| !m.trim().is_empty()) {
            let id = normalize_module_id(m)?;
            if self.module(&id)?.is_none() {
                bail!("no module `{id}` — a risk on it would never reach a brief");
            }
            modules.push(id);
        }
        if modules.is_empty() {
            bail!("a risk needs at least one module");
        }
        let existing: Vec<String> = self.risks()?.into_iter().map(|r| r.meta.id).collect();
        let free = |id: &str| !existing.iter().any(|e| e == id) && !self.risks_dir().join(format!("{id}.md")).exists();
        let id = match new.id.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
            Some(id) => {
                let safe = !id.starts_with('.') && id.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c));
                if !safe {
                    bail!("invalid risk id `{id}`: use letters, digits, `-`, `_`, `.`");
                }
                if !free(id) {
                    bail!("risk `{id}` already exists");
                }
                id.to_string()
            }
            None => {
                let base = Some(slugify(title)).filter(|s| !s.is_empty()).unwrap_or_else(|| "risk".into());
                let mut id = base.clone();
                let mut n = 2;
                while !free(&id) {
                    id = format!("{base}-{n}");
                    n += 1;
                }
                id
            }
        };
        let meta = RiskMeta {
            id: id.clone(),
            title: title.to_string(),
            severity: new.severity,
            status: RiskStatus::Open,
            modules,
            files: new.files.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect(),
            found: new.found.unwrap_or_else(|| chrono::Local::now().date_naive()),
        };
        let path = self.risks_dir().join(format!("{id}.md"));
        std::fs::create_dir_all(self.risks_dir())?;
        std::fs::write(&path, frontmatter::render(&meta, &new.render_body())?)?;
        self.load_risk(&path)
    }

    /// Changes the `status:` line in place, so comments, unknown keys and the body stay as written.
    pub fn set_risk_status(&self, id: &str, status: RiskStatus) -> Result<Risk> {
        let risk = self.risk(id)?.with_context(|| format!("no risk `{id}`"))?;
        let path = self.root.join(&risk.file);
        let text = std::fs::read_to_string(&path)?;
        let updated = replace_status(&text, status).with_context(|| format!("no `status:` line in {}", risk.file))?;
        std::fs::write(&path, updated)?;
        self.load_risk(&path)
    }

    // ---- search ---------------------------------------------------------

    /// BM25 search over module docs, log entries and risks (see [`crate::search`]).
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        Ok(crate::search::search_all(&self.modules()?, &self.entries()?, &self.risks()?, query, limit))
    }
}
