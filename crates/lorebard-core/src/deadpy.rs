//! Unused code in Python repos, the counterpart of the JS/TS analysis in [`crate::deadcode`].
//!
//! * **Dead files** can't be reached by imports from an entry point: `__main__.py`, `main.py`,
//!   `manage.py`, `app.py`, files with an `if __name__ == "__main__"` guard, celery and Django
//!   conventions, migration and script folders, and modules named by pyproject scripts or deploy
//!   files (`uvicorn app.main:app`, `celery -A app.tasks.celery_app`).
//! * **Unused definitions** are top-level `def`/`class` in reachable files, imported by nobody and
//!   not used in their own file. Anything under a registering decorator (`@router.get`, `@app.task`)
//!   or a mapped base class is skipped: the framework calls it, not an import.
//!
//! Python is only parsed here, never run. Tests don't count as use. Modules loaded by a computed
//! name are invisible, so such sites are listed in [`PyScan::dynamic`] for the report to name.

use crate::deadcode::{line_of, normalize, word_count, RepoResult, MAX_FILE_BYTES, SKIP_DIRS};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

const PY_SKIP_DIRS: &[&str] = &["__pycache__", "venv", "env", "site-packages", "htmlcov", "eggs", "wheels"];
/// Started by name, whatever imports them.
const ENTRY_FILES: &[&str] = &[
    "__main__.py",
    "main.py",
    "manage.py",
    "app.py",
    "wsgi.py",
    "asgi.py",
    "setup.py",
    "celery.py",
    "celery_app.py",
    "celeryconfig.py",
    "gunicorn.conf.py",
    "fabfile.py",
    "noxfile.py",
];
const ENTRY_DIRS: &[&str] =
    &["migrations", "migration", "alembic", "scripts", "script", "bin", "tools", "seeds", "seed", "commands"];
/// Found by the framework but ordinary modules otherwise: their files are reachable, while their
/// undecorated helpers are still checked.
const CELERY_FILES: &[&str] = &["tasks.py"];
const CELERY_DIRS: &[&str] = &["tasks", "workers"];
const DJANGO_FILES: &[&str] = &[
    "settings.py",
    "urls.py",
    "models.py",
    "views.py",
    "admin.py",
    "apps.py",
    "forms.py",
    "signals.py",
    "serializers.py",
];
const DEPLOY_FILES: &[&str] =
    &["pyproject.toml", "setup.cfg", "Procfile", "Makefile", "ecosystem.config.js", "tox.ini", "fly.toml"];
/// Decorators that wrap a function without registering it anywhere.
const NEUTRAL_DECORATORS: &[&str] = &[
    "dataclass",
    "staticmethod",
    "classmethod",
    "property",
    "wraps",
    "cache",
    "lru_cache",
    "cached_property",
    "total_ordering",
    "contextmanager",
    "asynccontextmanager",
    "overload",
    "override",
    "final",
    "runtime_checkable",
    "retry",
    "unique",
];
/// Subclasses are collected by a metaclass or the framework: an ORM table needs no import of its name.
const REGISTERED_BASES: &[&str] = &["Base", "DeclarativeBase", "Model", "SQLModel", "AppConfig", "BaseCommand"];
const DYNAMIC_CALLS: &[&str] = &[
    "import_module(",
    "__import__(",
    "iter_modules(",
    "walk_packages(",
    "autodiscover_tasks(",
    "entry_points(",
    "spec_from_file_location(",
];

#[derive(Debug, Default)]
pub struct PyScan {
    pub result: RepoResult,
    /// `path:line` of each module load whose target isn't a literal.
    pub dynamic: Vec<String>,
}

type Names = Option<HashSet<String>>;

#[derive(Debug, PartialEq)]
enum Import {
    /// `import a.b` / `import a.b as c`
    Module { dotted: String, alias: Option<String> },
    /// `from ..a.b import c as d, e`; (name, local) pairs; `star` for `import *`.
    From { level: usize, module: String, names: Vec<(String, String)>, star: bool },
}

#[derive(Debug, Default)]
struct PyFile {
    /// Code without comments, docstrings and import statements; other strings stay, so `f"{x.y}"`
    /// and `__all__` count as uses.
    body: String,
    lines: usize,
    imports: Vec<Import>,
    /// (name, kind, line)
    defs: Vec<(String, String, usize)>,
    strings: Vec<String>,
    main_guard: bool,
    /// Top-level names may be reached by `globals()[...]`.
    uses_globals: bool,
    dynamic: Vec<usize>,
}

/// Comments and strings blanked out with line breaks kept. Returns (code with ordinary strings kept,
/// code with every string blanked, the single-line non-f strings).
fn mask(text: &str) -> (String, String, Vec<String>) {
    let b: Vec<char> = text.chars().collect();
    let (mut code, mut bare) = (String::with_capacity(text.len()), String::with_capacity(text.len()));
    let mut strings = Vec::new();
    let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '#' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '"' || c == '\'' {
            let mut back = i;
            while back > 0 && b[back - 1].is_ascii_alphabetic() && i - back < 2 {
                back -= 1;
            }
            let formatted = b[back..i].iter().any(|p| matches!(p, 'f' | 'F'));
            let triple = b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c);
            let open = if triple { 3 } else { 1 };
            let start = i;
            i += open;
            while i < b.len() {
                let closes = if triple {
                    b[i] == c && b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c)
                } else {
                    b[i] == c || b[i] == '\n'
                };
                if closes {
                    break;
                }
                i += if b[i] == '\\' { 2 } else { 1 };
            }
            let end = (i + if b.get(i) == Some(&c) { open } else { 0 }).min(b.len());
            let span = &b[start..end];
            bare.extend(span.iter().map(|c| blank(*c)));
            if triple && !formatted {
                code.extend(span.iter().map(|c| blank(*c)));
            } else {
                code.extend(span.iter());
            }
            if !triple && !formatted && end - start >= 2 {
                strings.push(b[start + 1..end - 1].iter().collect());
            }
            i = end;
        } else {
            code.push(c);
            bare.push(c);
            i += 1;
        }
    }
    (code, bare, strings)
}

fn balance(line: &str) -> i32 {
    line.chars()
        .map(|c| match c {
            '(' | '[' | '{' => 1,
            ')' | ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

fn ident(s: &str) -> &str {
    let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    &s[..end]
}

fn parse_import(stmt: &str, out: &mut Vec<Import>) {
    let stmt = stmt.trim();
    let pair = |part: &str| -> Option<(String, Option<String>)> {
        let words: Vec<&str> = part.split_whitespace().collect();
        match words.as_slice() {
            [n] => Some((n.to_string(), None)),
            [n, "as", a] => Some((n.to_string(), Some(a.to_string()))),
            _ => None,
        }
    };
    if let Some(rest) = stmt.strip_prefix("import ") {
        out.extend(rest.split(',').filter_map(pair).map(|(dotted, alias)| Import::Module { dotted, alias }));
    } else if let Some(rest) = stmt.strip_prefix("from ") {
        let rest = rest.replace("import(", "import (");
        let Some((module, names)) = rest.split_once(" import ") else { return };
        let module = module.trim();
        let level = module.chars().take_while(|c| *c == '.').count();
        let names = names.trim().trim_start_matches('(').trim_end_matches(')');
        let star = names.trim() == "*";
        let names = names
            .split(',')
            .filter_map(pair)
            .filter(|(n, _)| n != "*")
            .map(|(n, a)| (n.clone(), a.unwrap_or(n)))
            .collect();
        out.push(Import::From { level, module: module[level..].to_string(), names, star });
    }
}

fn parse(text: &str) -> PyFile {
    let (code, bare, strings) = mask(text);
    let lines: Vec<&str> = bare.split('\n').collect();
    let mut body: Vec<&str> = code.split('\n').collect();
    let mut file = PyFile { lines: text.lines().count(), strings, ..Default::default() };
    let mut pending: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i].trim_end();
        let t = raw.trim_start();
        if depth == 0 && !t.is_empty() {
            if t.starts_with("import ") || t.starts_with("from ") {
                let start = i;
                let mut stmt = t.to_string();
                let mut open = balance(t);
                while (open > 0 || stmt.ends_with('\\')) && i + 1 < lines.len() {
                    i += 1;
                    stmt = format!("{} {}", stmt.trim_end_matches('\\'), lines[i].trim());
                    open += balance(lines[i]);
                }
                stmt.split(';').for_each(|s| parse_import(s, &mut file.imports));
                body[start..=i].iter_mut().for_each(|l| *l = "");
                i += 1;
                continue;
            }
            if let Some(d) = raw.strip_prefix('@') {
                pending.push(d.split(['(', ' ']).next().unwrap_or(d).to_string());
            } else {
                let rest = raw.strip_prefix("async ").unwrap_or(raw);
                let found = match (rest.strip_prefix("def "), rest.strip_prefix("class ")) {
                    (Some(r), _) => Some(("function", r.trim_start())),
                    (_, Some(r)) => Some(("class", r.trim_start())),
                    _ => None,
                };
                if let Some((kind, r)) = found {
                    let name = ident(r);
                    let mut head = r[name.len()..].to_string();
                    let mut j = i;
                    while kind == "class" && balance(&head) > 0 && j + 1 < lines.len() {
                        j += 1;
                        head.push_str(lines[j]);
                    }
                    let registering =
                        pending.iter().any(|d| !NEUTRAL_DECORATORS.contains(&d.rsplit('.').next().unwrap_or(d)));
                    let mapped = kind == "class"
                        && head
                            .trim_start_matches('(')
                            .split([',', ')'])
                            .any(|b| REGISTERED_BASES.contains(&b.trim().rsplit('.').next().unwrap_or("")));
                    let dunder = name.starts_with("__") && name.ends_with("__");
                    if !name.is_empty() && !registering && !mapped && !dunder {
                        file.defs.push((name.to_string(), kind.to_string(), i + 1));
                    }
                }
                pending.clear();
            }
        }
        depth = (depth + balance(raw)).max(0);
        i += 1;
    }
    let body = body.join("\n");
    file.main_guard = body.lines().any(|l| l.contains("__name__") && l.contains("__main__"));
    file.uses_globals = body.contains("globals()") || body.contains("sys.modules[__name__]");
    for call in DYNAMIC_CALLS {
        for (pos, _) in body.match_indices(call) {
            let arg = body[pos + call.len()..].trim_start();
            if !arg.starts_with(['"', '\'']) {
                file.dynamic.push(line_of(&body, pos));
            }
        }
    }
    file.dynamic.sort_unstable();
    file.body = body;
    file
}

/// Which attributes of the module bound to `binding` are used; `None` when it escapes as a value
/// (passed around, `getattr`), so that any name in it may be used.
fn attr_names(body: &str, binding: &str) -> Names {
    let mut names = HashSet::new();
    for (pos, _) in body.match_indices(binding) {
        let before = body[..pos].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let after = &body[pos + binding.len()..];
        match after.chars().next() {
            Some(c) if c.is_alphanumeric() || c == '_' => {}
            Some('.') if !ident(&after[1..]).is_empty() => {
                names.insert(ident(&after[1..]).to_string());
            }
            _ => return None,
        }
    }
    Some(names)
}

fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("test_")
        || name.ends_with("_test.py")
        || name == "conftest.py"
        || name == "tests.py"
        || path.split('/').any(|s| matches!(s, "test" | "tests" | "testing" | "__tests__" | "fixtures"))
}

fn python_files(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0
                || e.file_type().is_file()
                || !(name.starts_with('.')
                    || SKIP_DIRS.contains(&name.as_ref())
                    || PY_SKIP_DIRS.contains(&name.as_ref())
                    || e.path().join("pyvenv.cfg").exists())
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES))
        .filter(|e| e.path().extension().is_some_and(|x| x == "py"))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(|p| p.to_string_lossy().replace('\\', "/")))
        .filter(|p| !is_test(p))
        .collect();
    out.sort();
    out
}

fn join(base: &str, parts: &[&str]) -> String {
    let tail = parts.join("/");
    match (base.is_empty(), tail.is_empty()) {
        (true, _) => tail,
        (_, true) => base.to_string(),
        _ => format!("{base}/{tail}"),
    }
}

struct Resolver<'a> {
    files: &'a HashSet<&'a str>,
}

impl<'a> Resolver<'a> {
    /// `<base>/a/b.py` or the package `<base>/a/b/__init__.py`.
    fn lookup(&self, base: &str, parts: &[&str]) -> Option<&'a str> {
        let p = join(base, parts);
        if p.is_empty() {
            return self.files.get("__init__.py").copied();
        }
        let package = format!("{p}/__init__.py");
        self.files.get(format!("{p}.py").as_str()).or_else(|| self.files.get(package.as_str())).copied()
    }

    /// Where a top-level name can come from: the repo root, `src/`, then the folders above the
    /// importing file, as `sys.path` would have them for a script run from there.
    fn bases(&self, from_dir: &str) -> Vec<String> {
        let mut out = vec![String::new(), "src".to_string()];
        let mut dir = from_dir;
        while !dir.is_empty() {
            out.push(dir.to_string());
            dir = dir.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        }
        out
    }

    /// `a.b.c` or `a.b:attr` → the deepest module that exists, and the first name after it.
    fn dotted(&self, from_dir: &str, reference: &str) -> Option<(&'a str, Option<String>)> {
        let (module, attr) = reference.split_once(':').map_or((reference, None), |(m, a)| (m, Some(a)));
        let parts: Vec<&str> = module.split('.').collect();
        if parts.iter().any(|p| p.is_empty() || ident(p).len() != p.len()) {
            return None;
        }
        for base in self.bases(from_dir) {
            for len in (1..=parts.len()).rev() {
                if let Some(f) = self.lookup(&base, &parts[..len]) {
                    let name = parts.get(len).map(|s| s.to_string()).or_else(|| attr.map(|a| ident(a).to_string()));
                    return Some((f, name));
                }
            }
        }
        None
    }

    fn resolve(&self, dir: &str, file: &PyFile, import: &Import, edges: &mut Vec<(&'a str, Names)>) {
        match import {
            Import::Module { dotted, alias } => {
                let parts: Vec<&str> = dotted.split('.').collect();
                let Some(target) = self.bases(dir).iter().find_map(|b| self.lookup(b, &parts)) else { return };
                let binding = alias.as_deref().unwrap_or(dotted);
                edges.push((target, attr_names(&file.body, binding)));
            }
            Import::From { level, module, names, star } => {
                let parts: Vec<&str> = module.split('.').filter(|s| !s.is_empty()).collect();
                let bases = if *level > 0 {
                    let mut up: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
                    if *level - 1 > up.len() {
                        return;
                    }
                    up.truncate(up.len() - (*level - 1));
                    vec![up.join("/")]
                } else {
                    self.bases(dir)
                };
                for base in bases {
                    let target = self.lookup(&base, &parts);
                    let mut found = false;
                    for (name, local) in names {
                        let mut sub = parts.clone();
                        sub.push(name);
                        if let Some(f) = self.lookup(&base, &sub) {
                            edges.push((f, attr_names(&file.body, local)));
                            found = true;
                        }
                    }
                    if let Some(t) = target {
                        let used = (!*star).then(|| names.iter().map(|(n, _)| n.clone()).collect());
                        edges.push((t, used));
                        found = true;
                    }
                    if found {
                        return;
                    }
                }
            }
        }
    }
}

/// Text of the files that start things, looking up to the git root: in a monorepo the compose file
/// sits above the service.
fn deploy_texts(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for dir in root.ancestors() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let wanted = DEPLOY_FILES.contains(&name.as_str())
                || name.starts_with("Dockerfile")
                || ((name.starts_with("docker-compose") || name.starts_with("compose"))
                    && (name.ends_with(".yml") || name.ends_with(".yaml")));
            if wanted && entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE_BYTES) {
                out.extend(std::fs::read_to_string(entry.path()));
            }
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    out
}

/// `app.main:app`, `app.tasks.celery_app`, `src/run.py` in a deploy file.
fn deploy_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '[' | ']' | '=' | '`'))
        .map(|t| t.trim_start_matches("./"))
        .filter(|t| t.contains(':') || t.contains('.'))
}

pub fn analyze_repo(root: &Path) -> PyScan {
    let files = python_files(root);
    let mut scan = PyScan::default();
    if files.is_empty() {
        return scan;
    }
    let set: HashSet<&str> = files.iter().map(String::as_str).collect();
    let resolver = Resolver { files: &set };
    let parsed: HashMap<&str, PyFile> =
        files.iter().filter_map(|f| Some((f.as_str(), parse(&std::fs::read_to_string(root.join(f)).ok()?)))).collect();

    // Entry points. `soft` ones are reachable but keep their definitions under review.
    let django = set.iter().any(|f| f.rsplit('/').next() == Some("manage.py"));
    let root_package = set.contains("__init__.py");
    let mut entries: HashSet<&str> = HashSet::new();
    let mut soft: HashSet<&str> = HashSet::new();
    for f in &files {
        let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
        let segs: Vec<&str> = dir.split('/').collect();
        let main_guard = parsed.get(f.as_str()).is_some_and(|p| p.main_guard);
        if ENTRY_FILES.contains(&name)
            || main_guard
            || (dir.is_empty() && !root_package)
            || segs.iter().any(|s| ENTRY_DIRS.contains(s))
        {
            entries.insert(f);
        } else if CELERY_FILES.contains(&name)
            || segs.iter().any(|s| CELERY_DIRS.contains(s))
            || (django && DJANGO_FILES.contains(&name))
            || (django && segs.contains(&"templatetags"))
        {
            soft.insert(f);
        }
    }
    let mut named: Vec<(&str, Option<String>)> = Vec::new();
    let deploy = deploy_texts(root);
    for token in deploy.iter().flat_map(|t| deploy_tokens(t)) {
        if let Some(file) = token.strip_suffix(".py").and_then(|_| set.get(normalize(token).as_str()).copied()) {
            named.push((file, None));
        } else if let Some(hit) = resolver.dotted("", token) {
            named.push(hit);
        }
    }
    entries.extend(named.iter().map(|(f, _)| *f));

    // Import graph, with dotted strings (`send_task("app.tasks.x.run")`, `"app.main:app"`) as edges.
    let mut edges: HashMap<&str, Vec<(&str, Names)>> = HashMap::new();
    for (f, p) in &parsed {
        let dir = f.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let out = edges.entry(*f).or_default();
        p.imports.iter().for_each(|i| resolver.resolve(dir, p, i, out));
        for s in p.strings.iter().filter(|s| s.contains('.') || s.contains(':')) {
            if let Some((target, name)) = resolver.dotted(dir, s) {
                if target != *f {
                    out.push((target, Some(name.into_iter().collect())));
                }
            }
        }
    }

    let mut reachable: HashSet<&str> = entries.iter().chain(&soft).copied().collect();
    let mut queue: VecDeque<&str> = reachable.iter().copied().collect();
    while let Some(f) = queue.pop_front() {
        // Importing a module runs the `__init__.py` of every package above it.
        let mut dir = f.rsplit_once('/').map(|(d, _)| d);
        let mut parents = Vec::new();
        while let Some(d) = dir {
            parents.extend(set.get(format!("{d}/__init__.py").as_str()).copied());
            dir = d.rsplit_once('/').map(|(p, _)| p);
        }
        let targets = edges.get(f).into_iter().flatten().map(|(t, _)| *t);
        for t in parents.into_iter().chain(targets).collect::<Vec<_>>() {
            if reachable.insert(t) {
                queue.push_back(t);
            }
        }
    }

    let mut result = RepoResult { files: files.len(), entries: entries.len() + soft.len(), ..Default::default() };
    for f in &files {
        let Some(p) = parsed.get(f.as_str()) else { continue };
        scan.dynamic.extend(p.dynamic.iter().map(|l| format!("{f}:{l}")));
        let empty_init = f.ends_with("__init__.py") && p.body.trim().is_empty() && p.imports.is_empty();
        if !reachable.contains(f.as_str()) && !empty_init {
            result.dead_files.push((f.clone(), p.lines));
        }
    }

    let mut used: HashMap<&str, Names> = HashMap::new();
    for (target, names) in edges.values().flatten() {
        let slot = used.entry(target).or_insert_with(|| Some(HashSet::new()));
        match (names, slot.as_mut()) {
            (None, _) => *slot = None,
            (Some(n), Some(s)) => s.extend(n.iter().cloned()),
            (Some(_), None) => {}
        }
    }
    for f in &files {
        let f = f.as_str();
        if !reachable.contains(f) || entries.contains(f) {
            continue;
        }
        let Some(p) = parsed.get(f).filter(|p| !p.uses_globals) else { continue };
        let names = match used.get(f) {
            Some(None) => continue,
            Some(Some(n)) => Some(n),
            None => None,
        };
        for (name, kind, line) in &p.defs {
            if !names.is_some_and(|n| n.contains(name)) && word_count(&p.body, name) <= 1 {
                result.dead_exports.push((f.to_string(), name.clone(), kind.clone(), *line));
            }
        }
    }
    scan.result = result;
    scan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (p, s) in files {
            let path = tmp.path().join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, s).unwrap();
        }
        // Stop the search for deploy files at the fixture.
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        tmp
    }

    fn dead(s: &PyScan) -> Vec<&str> {
        s.result.dead_files.iter().map(|(p, _)| p.as_str()).collect()
    }

    fn unused(s: &PyScan) -> Vec<(&str, &str)> {
        s.result.dead_exports.iter().map(|(p, n, ..)| (p.as_str(), n.as_str())).collect()
    }

    #[test]
    fn parses_every_import_form() {
        let p = parse(
            "import a.b, c as d\nfrom x.y import (\n    one,  # note\n    two as deux,\n)\nfrom . import sib\n\
             from ..up import *\nfrom z import q, \\\n    r\n\ndef f():\n    from lazy.mod import thing\n\n\
             s = \"\"\"\nimport fake\n\"\"\"\n# import nope\n",
        );
        let module = |d: &str, a: Option<&str>| Import::Module { dotted: d.into(), alias: a.map(String::from) };
        assert_eq!(p.imports[0], module("a.b", None));
        assert_eq!(p.imports[1], module("c", Some("d")));
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            p.imports[2],
            Import::From {
                level: 0,
                module: "x.y".into(),
                names: vec![pair("one", "one"), pair("two", "deux")],
                star: false
            }
        );
        assert_eq!(
            p.imports[3],
            Import::From { level: 1, module: "".into(), names: vec![pair("sib", "sib")], star: false }
        );
        assert_eq!(p.imports[4], Import::From { level: 2, module: "up".into(), names: vec![], star: true });
        assert!(matches!(&p.imports[5], Import::From { names, .. } if names.len() == 2));
        assert!(matches!(&p.imports[6], Import::From { module, .. } if module == "lazy.mod"));
        assert_eq!(p.imports.len(), 7);
    }

    #[test]
    fn skips_registered_definitions() {
        let p = parse(
            "@router.get(\n    '/x'\n)\nasync def route():\n    pass\n\n@dataclass\nclass Plain:\n    pass\n\n\
             class Row(Base):\n    pass\n\nclass Row2(db.Model):\n    pass\n\nclass Out(BaseModel):\n    pass\n\n\
             async def helper():\n    pass\n\n    def inner():\n        pass\n\ndef __getattr__(n):\n    pass\n",
        );
        let names: Vec<&str> = p.defs.iter().map(|(n, ..)| n.as_str()).collect();
        assert_eq!(names, vec!["Plain", "Out", "helper"]);
    }

    #[test]
    fn finds_dead_files_and_definitions() {
        let t = repo(&[
            ("app/__init__.py", ""),
            (
                "app/main.py",
                "from app.core.util import used\nfrom . import svc\nimport app.core.mod as m\nused()\nsvc.run()\nm.called()\n",
            ),
            ("app/core/__init__.py", ""),
            ("app/core/util.py", "def used():\n    pass\n\ndef unused():\n    pass\n\ndef _local():\n    pass\n\n_local()\n"),
            ("app/core/mod.py", "def called():\n    pass\n\nclass NeverCalled:\n    pass\n"),
            ("app/svc.py", "def run():\n    pass\n\ndef idle():\n    pass\n"),
            ("app/orphan.py", "def x():\n    pass\n"),
            ("app/dead_pkg/__init__.py", ""),
            ("app/dead_pkg/thing.py", "VALUE = 1\n"),
            ("app/tasks/jobs.py", "@app.task\ndef job():\n    pass\n\ndef helper():\n    pass\n"),
            ("alembic/versions/001.py", "def upgrade():\n    pass\n"),
            ("tools/gen.py", "print('x')\n"),
            ("app/cli.py", "if __name__ == '__main__':\n    print(1)\n"),
            ("tests/test_x.py", "from app.orphan import x\nfrom app.svc import idle\n"),
            ("venv/lib/skip.py", "def nope():\n    pass\n"),
        ]);
        let s = analyze_repo(t.path());
        assert_eq!(dead(&s), vec!["app/dead_pkg/thing.py", "app/orphan.py"]);
        assert_eq!(
            unused(&s),
            vec![
                ("app/core/mod.py", "NeverCalled"),
                ("app/core/util.py", "unused"),
                ("app/svc.py", "idle"),
                ("app/tasks/jobs.py", "helper"),
            ]
        );
    }

    #[test]
    fn resolves_scripts_relative_imports_and_namespace_packages() {
        let t = repo(&[
            // A package at the repo root, run with `python -m`.
            ("__init__.py", ""),
            ("__main__.py", "from .worker import start\nfrom .lib.a import f\nstart()\nf()\n"),
            ("worker.py", "from .lib import b\n\ndef start():\n    b.g()\n"),
            ("lib/a.py", "from ..worker import start\n\ndef f():\n    pass\n"),
            ("lib/b.py", "def g():\n    pass\n"),
            ("config.py", "X = 1\n"),
            // A plain script dir: sibling import with no package.
            ("srv/run.py", "if __name__ == \"__main__\":\n    import helper\n    helper.go()\n"),
            ("srv/helper.py", "def go():\n    pass\n"),
        ]);
        let s = analyze_repo(t.path());
        assert_eq!(dead(&s), vec!["config.py"]);
        assert!(unused(&s).is_empty(), "{:?}", unused(&s));
    }

    #[test]
    fn follows_deploy_files_and_dotted_strings() {
        let t = repo(&[
            ("pyproject.toml", "[project.scripts]\nmytool = \"pkg.cli:entry\"\n"),
            ("Dockerfile", "CMD [\"uvicorn\", \"svc.server:api\"]\n"),
            ("docker-compose.yml", "command: celery -A svc.queue worker\n"),
            ("pkg/cli.py", "def entry():\n    pass\n"),
            ("svc/server.py", "api = 1\n"),
            ("svc/queue.py", "app.send_task(\"svc.later.run\")\n"),
            ("svc/later.py", "def run():\n    pass\n\ndef skipped():\n    pass\n"),
            ("svc/lost.py", "x = 1\n"),
        ]);
        let s = analyze_repo(t.path());
        assert_eq!(dead(&s), vec!["svc/lost.py"]);
        assert_eq!(unused(&s), vec![("svc/later.py", "skipped")]);
    }

    #[test]
    fn module_values_and_globals_keep_definitions_alive() {
        let t = repo(&[
            ("main.py", "import a\nimport b\nregister(a)\nb.known()\n"),
            ("pkg_a/__init__.py", ""),
            ("a.py", "def anything():\n    pass\n"),
            ("b.py", "def known():\n    pass\n\ndef other():\n    pass\n"),
            ("c.py", "import d\n"),
            ("d.py", "def by_name():\n    pass\n\nglobals()['by_' + 'name']()\n"),
        ]);
        let s = analyze_repo(t.path());
        // Root files are entries here, so check the definitions of a package instead.
        assert!(dead(&s).is_empty());
        let t = repo(&[
            ("main.py", "from p import a, b\nregister(a)\nb.known()\n"),
            ("p/__init__.py", ""),
            ("p/a.py", "def anything():\n    pass\n"),
            ("p/b.py", "def known():\n    pass\n\ndef other():\n    pass\n"),
            ("p/d.py", "def by_name():\n    pass\n\nglobals()['by_name']()\n"),
            ("main2.py", "import p.d\n"),
        ]);
        let s = analyze_repo(t.path());
        assert_eq!(unused(&s), vec![("p/b.py", "other")]);
    }

    #[test]
    fn names_dynamic_loading() {
        let t = repo(&[
            ("main.py", "import importlib\nimport plugin_host\n"),
            (
                "plugin_host.py",
                "import importlib\n\nm = importlib.import_module(name)\nk = importlib.import_module('fixed')\n",
            ),
        ]);
        let s = analyze_repo(t.path());
        assert_eq!(s.dynamic, vec!["plugin_host.py:3"]);
    }

    #[test]
    fn an_empty_tree_is_no_scan() {
        let t = repo(&[("a.txt", "x")]);
        assert_eq!(analyze_repo(t.path()).result.files, 0);
    }
}
