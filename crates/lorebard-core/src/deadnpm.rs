//! npm packages declared in `package.json` that nothing uses.
//!
//! A false alarm here costs a broken build, so a dependency is only reported after every way of
//! using it without an `import` is ruled out: type packages, a quoted mention in any source or test
//! file, its name or binary in scripts and config files (eslint short names included), and being a
//! peer of another installed dependency. A package seen only in unreachable files is reported, marked
//! as such: it goes away together with those files.

use crate::deadcode::{read_json, MAX_FILE_BYTES, SKIP_DIRS, SOURCE_EXT};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Sources that can name a package in a quoted string, on top of [`SOURCE_EXT`].
const MARKUP_EXT: &[&str] = &["vue", "svelte", "astro", "mdx", "css", "scss", "sass", "less", "html"];
/// Non-source text that wires tools together.
const TOOL_EXT: &[&str] = &["json", "yml", "yaml", "toml", "sh", "cjs", "mjs"];
const HIDDEN_DIRS: &[&str] = &[".github", ".husky", ".circleci", ".storybook", ".vscode"];
const LOCK_FILES: &[&str] = &["package-lock.json", "pnpm-lock.yaml", "yarn.lock", "npm-shrinkwrap.json"];
/// Used by the toolchain with no mention in the project when `node_modules` isn't there to ask.
const IMPLICIT: &[&str] = &["typescript", "tslib"];
/// Binary names that differ from the package, for checkouts without `node_modules`.
const KNOWN_BINS: &[(&str, &str)] = &[
    ("typescript", "tsc"),
    ("@nestjs/cli", "nest"),
    ("@angular/cli", "ng"),
    ("@biomejs/biome", "biome"),
    ("@playwright/test", "playwright"),
    ("@swc/cli", "swc"),
    ("@babel/cli", "babel"),
    ("vitest", "vitest"),
];

#[derive(Debug, PartialEq)]
pub struct UnusedDep {
    /// Repo-relative path of the `package.json`.
    pub manifest: String,
    pub name: String,
    pub version: String,
    pub dev: bool,
    pub only_dead: bool,
}

#[derive(Default)]
struct Scanned {
    /// Package names in quotes.
    quoted: HashSet<String>,
    /// Bare words of a config file: `plugin:react/recommended`, `tsc`.
    words: HashSet<String>,
}

/// `@a/b/c` → `@a/b`, `a/b` → `a`.
fn package_of(spec: &str) -> Option<&str> {
    let spec = spec.strip_prefix("npm:").unwrap_or(spec);
    if spec.is_empty() || spec.starts_with(['.', '/', '#', '~']) {
        return None;
    }
    let mut parts = spec.splitn(3, '/');
    let first = parts.next()?;
    if first.starts_with('@') {
        let second = parts.next()?;
        return Some(&spec[..first.len() + 1 + second.len()]);
    }
    Some(first)
}

fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '-' | '_' | '.' | ':')
}

/// Every `'pkg'`, `"pkg/sub"` and `` `pkg` `` in the text. Each quote is tried as an opening one, so
/// an apostrophe in prose can't shift the pairing.
fn quoted(text: &str, out: &mut HashSet<String>) {
    for (i, c) in text.char_indices() {
        if !matches!(c, '\'' | '"' | '`') {
            continue;
        }
        let rest = &text[i + 1..];
        let end = rest.find(|x: char| !in_name(x)).unwrap_or(rest.len());
        if end > 0 && rest[end..].starts_with(c) {
            out.extend(package_of(&rest[..end]).map(String::from));
        }
    }
}

/// `node -r pkg/register` and `--require pkg`, which ops scripts often spell only in a usage comment.
fn preloaded(text: &str, out: &mut HashSet<String>) {
    for flag in ["-r ", "--require "] {
        for (i, _) in text.match_indices(flag) {
            if text[..i].ends_with(|c: char| c.is_whitespace()) {
                let rest = &text[i + flag.len()..];
                let end = rest.find(|x: char| !in_name(x)).unwrap_or(rest.len());
                out.extend(package_of(&rest[..end]).map(String::from));
            }
        }
    }
}

fn words(text: &str, out: &mut HashSet<String>) {
    for raw in text.split(|c: char| !in_name(c)) {
        // `autoprefixer:` is a key, `plugin:react/recommended` a prefixed name.
        let raw = raw.trim_end_matches(':');
        let w = raw.rsplit(':').next().unwrap_or(raw).trim_matches(|c| c == '.' || c == '-');
        if !w.is_empty() {
            out.insert(w.to_string());
            out.extend(package_of(w).map(String::from));
        }
    }
}

/// Short names that eslint expands: `react` for `eslint-plugin-react`, `next` for `eslint-config-next`,
/// `@scope` for `@scope/eslint-plugin`.
fn eslint_short(dep: &str) -> Option<&str> {
    dep.strip_prefix("eslint-plugin-")
        .or_else(|| dep.strip_prefix("eslint-config-"))
        .or_else(|| dep.strip_suffix("/eslint-plugin"))
        .or_else(|| dep.strip_suffix("/parser"))
        .or_else(|| dep.strip_suffix("/eslint-config"))
}

/// Keys of the installed package: its binaries and peers. `None` without `node_modules`.
fn installed(dir: &Path, dep: &str) -> (Vec<String>, Vec<String>) {
    let Some(pkg) = read_json(&dir.join("node_modules").join(dep).join("package.json")) else {
        return Default::default();
    };
    let bins = match pkg.get("bin") {
        Some(Value::String(_)) => vec![dep.rsplit('/').next().unwrap_or(dep).to_string()],
        Some(Value::Object(m)) => m.keys().cloned().collect(),
        _ => vec![],
    };
    let peers = pkg.get("peerDependencies").and_then(Value::as_object).map(|m| m.keys().cloned().collect());
    (bins, peers.unwrap_or_default())
}

fn is_tool_file(path: &str, ext: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    TOOL_EXT.contains(&ext)
        || name.contains(".config.")
        || name.contains("rc") && (name.starts_with('.') || ext.is_empty())
        || name.starts_with("Dockerfile")
        || name == "Makefile"
        || path.starts_with(".husky/")
}

fn collect(root: &Path) -> (HashMap<String, Scanned>, Vec<String>) {
    let mut files = HashMap::new();
    let mut manifests = Vec::new();
    let walk = walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        e.depth() == 0
            || e.file_type().is_file()
            || !(SKIP_DIRS.contains(&name.as_ref()) || (name.starts_with('.') && !HIDDEN_DIRS.contains(&name.as_ref())))
    });
    for entry in walk.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() || entry.metadata().map_or(true, |m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if name == "package.json" {
            manifests.push(rel.clone());
            continue;
        }
        if LOCK_FILES.contains(&name) {
            continue;
        }
        let ext = entry.path().extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        let source = SOURCE_EXT.contains(&ext.as_str()) || MARKUP_EXT.contains(&ext.as_str());
        let tool = is_tool_file(&rel, &ext);
        if !source && !tool {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        let mut scanned = Scanned::default();
        quoted(&text, &mut scanned.quoted);
        preloaded(&text, &mut scanned.quoted);
        if tool {
            words(&text, &mut scanned.words);
        }
        files.insert(rel, scanned);
    }
    manifests.sort();
    (files, manifests)
}

/// Dependencies of every `package.json` in the repo that nothing uses. `dead` holds the unreachable
/// files of the import graph.
pub fn unused(root: &Path, dead: &HashSet<&str>) -> Vec<UnusedDep> {
    let (files, manifests) = collect(root);
    let mut out = Vec::new();
    for manifest in manifests {
        let Some(pkg) = read_json(&root.join(&manifest)) else { continue };
        let dir = manifest.strip_suffix("package.json").unwrap_or("");
        let declared = |key: &str, dev: bool| -> Vec<(String, String, bool)> {
            let deps = pkg.get(key).and_then(Value::as_object);
            deps.into_iter().flatten().map(|(n, v)| (n.clone(), v.as_str().unwrap_or("").to_string(), dev)).collect()
        };
        let mut deps = declared("dependencies", false);
        deps.extend(declared("devDependencies", true));
        // `serde_json` keeps file order or sorts, depending on who else enables `preserve_order`.
        deps.sort_by(|a, b| (a.2, &a.0).cmp(&(b.2, &b.0)));

        // The rest of the manifest (scripts, jest, eslintConfig, lint-staged…) is config too.
        let mut meta = pkg.clone();
        if let Some(m) = meta.as_object_mut() {
            for key in
                ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies", "name", "version"]
            {
                m.remove(key);
            }
        }
        let mut live = Scanned::default();
        words(&meta.to_string(), &mut live.words);
        quoted(&meta.to_string(), &mut live.quoted);
        let mut in_dead = HashSet::new();
        for (path, scanned) in files.iter().filter(|(p, _)| p.starts_with(dir)) {
            if dead.contains(path.as_str()) {
                in_dead.extend(scanned.quoted.iter().cloned());
            } else {
                live.quoted.extend(scanned.quoted.iter().cloned());
            }
            live.words.extend(scanned.words.iter().cloned());
        }

        let package_dir = root.join(dir);
        let info: HashMap<String, (Vec<String>, Vec<String>)> =
            deps.iter().map(|(n, ..)| (n.clone(), installed(&package_dir, n))).collect();
        let peers: HashSet<&str> = info.values().flat_map(|(_, p)| p.iter().map(String::as_str)).collect();
        let peers_known = info.values().any(|(b, p)| !b.is_empty() || !p.is_empty());

        for (name, version, dev) in deps {
            let (bins, _) = &info[name.as_str()];
            let known_bin = KNOWN_BINS.iter().any(|(p, b)| *p == name && live.words.contains(*b));
            let used = name.starts_with("@types/")
                || live.quoted.contains(&name)
                || live.words.contains(&name)
                || known_bin
                // vitest loads `@vitest/coverage-v8` and `@vitest/ui` itself, for `--coverage` and `--ui`.
                || name.strip_prefix("@vitest/").is_some_and(|f| live.words.contains(f.split('-').next().unwrap_or(f)))
                || bins.iter().any(|b| live.words.contains(b))
                || eslint_short(&name).is_some_and(|s| live.words.contains(s) && name.contains("eslint"))
                || peers.contains(name.as_str())
                || (!peers_known && IMPLICIT.contains(&name.as_str()));
            if !used {
                let only_dead = in_dead.contains(&name);
                out.push(UnusedDep { manifest: manifest.clone(), name, version, dev, only_dead });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_packages_from_quotes() {
        let mut q = HashSet::new();
        quoted(
            "import a from 'lodash/fp';\nimport(\"@scope/pkg/sub\");\nrequire(`dayjs`);\nimport x from './local';\n\
             // don't 'react'\n@import \"tailwindcss\";\nconst s = 'two words';",
            &mut q,
        );
        for name in ["lodash", "@scope/pkg", "dayjs", "react", "tailwindcss"] {
            assert!(q.contains(name), "{name}");
        }
        assert!(!q.contains("two") && !q.contains("./local"));
    }

    fn write(root: &Path, path: &str, text: &str) {
        std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        std::fs::write(root.join(path), text).unwrap();
    }

    #[test]
    fn reports_only_what_nothing_uses() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        write(
            r,
            "package.json",
            r#"{ "scripts": { "build": "tsc && vite build", "lint": "eslint .", "cov": "vitest run --coverage" },
              "jest": { "preset": "ts-jest" },
              "dependencies": { "imported": "1", "lazy": "1", "ghost": "^2", "dead-only": "1", "peer-of-tool": "1",
                                "css-pkg": "1", "binary-pkg": "1" },
              "devDependencies": { "@types/node": "1", "typescript": "5", "vite": "5", "eslint": "9", "ts-jest": "1",
                "test-helper": "1", "autoprefixer": "1", "eslint-plugin-react": "1", "eslint-config-next": "1",
                "ghost-dev": "1", "tool": "1", "preload-pkg": "1", "@vitest/coverage-v8": "1" } }"#,
        );
        write(r, "src/main.ts", "import x from 'imported';\nconst l = await import('lazy');");
        write(r, "src/old.ts", "import y from 'dead-only';");
        write(r, "scripts/fix.ts", "// run: npx ts-node -r preload-pkg/register scripts/fix.ts\n");
        write(r, "src/a.spec.ts", "import h from 'test-helper';");
        write(r, "src/app.css", "@import \"css-pkg/base.css\";");
        write(r, "postcss.config.js", "module.exports = { plugins: { autoprefixer: {} } };");
        write(r, ".eslintrc.json", r#"{ "extends": ["next/core-web-vitals", "plugin:react/recommended"] }"#);
        write(r, ".github/workflows/ci.yml", "run: bin-name --check");
        write(r, "node_modules/tool/package.json", r#"{ "peerDependencies": { "peer-of-tool": "*" } }"#);
        write(r, "node_modules/binary-pkg/package.json", r#"{ "bin": { "bin-name": "x.js" } }"#);

        let dead = HashSet::from(["src/old.ts"]);
        let found = unused(r, &dead);
        let names: Vec<(&str, bool, bool)> = found.iter().map(|d| (d.name.as_str(), d.dev, d.only_dead)).collect();
        assert_eq!(
            names,
            vec![
                ("dead-only", false, true),
                ("ghost", false, false),
                ("ghost-dev", true, false),
                ("tool", true, false)
            ]
        );
        assert_eq!(found[1].version, "^2");
        assert_eq!(found[1].manifest, "package.json");
    }

    #[test]
    fn a_nested_package_is_checked_against_its_own_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        write(r, "package.json", r#"{ "dependencies": { "shared": "1" } }"#);
        write(r, "packages/a/package.json", r#"{ "dependencies": { "only-root": "1" } }"#);
        write(r, "packages/a/index.ts", "import 'shared';");
        write(r, "root.ts", "import 'only-root';");
        let found = unused(r, &HashSet::new());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].manifest.as_str(), found[0].name.as_str()), ("packages/a/package.json", "only-root"));
    }
}
