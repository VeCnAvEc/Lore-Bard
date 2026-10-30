//! Module dependencies inferred from source imports, for repos whose modules are plain folders
//! (no workspace manifest to read them from). JS/TS `import … from` / `require()` / `import()` and
//! Python `import` / `from … import` are understood; an import counts when it lands inside another
//! module's folder, either relatively (`../wallet/wallet.service`) or through a root alias
//! (`src/modules/wallet`, `@/modules/wallet`, `app.services.billing`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

const JS_EXT: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];
const MAX_FILE_BYTES: u64 = 512 * 1024;

/// For each module (id → folder relative to `root`), the ids of other modules its files import.
pub fn infer(root: &Path, modules: &[(String, String)]) -> HashMap<String, Vec<String>> {
    // Longest folder first, so a nested module wins over its parent.
    let mut dirs: Vec<(&str, PathBuf, String)> =
        modules.iter().map(|(id, rel)| (id.as_str(), lexical(&root.join(rel)), alias_key(rel))).collect();
    dirs.sort_by_key(|(_, p, _)| std::cmp::Reverse(p.components().count()));

    let owner = |target: &Path| dirs.iter().find(|(_, d, _)| target.starts_with(d)).map(|(id, ..)| *id);
    let by_alias = |spec: &str| {
        let spec = alias_key(spec);
        dirs.iter()
            .find(|(.., key)| !key.is_empty() && (spec == *key || spec.starts_with(&format!("{key}/"))))
            .map(|(id, ..)| *id)
    };

    let mut out = HashMap::new();
    for (id, dir, _) in &dirs {
        let mut deps = BTreeSet::new();
        for file in source_files(dir) {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let python = file.extension().is_some_and(|e| e == "py");
            for spec in if python { python_specs(&text) } else { js_specs(&text) } {
                let target = if spec.starts_with('.') && !python {
                    owner(&lexical(&file.parent().unwrap_or(dir).join(&spec)))
                } else {
                    by_alias(&spec)
                };
                if let Some(t) = target.filter(|t| t != id) {
                    deps.insert(t.to_string());
                }
            }
        }
        if !deps.is_empty() {
            out.insert(id.to_string(), deps.into_iter().collect());
        }
    }
    out
}

/// `src/modules/wallet`, `@/modules/wallet`, `~/modules/wallet` and `modules.wallet` all become
/// `modules/wallet`, so a module folder and an aliased import of it compare equal.
fn alias_key(s: &str) -> String {
    let s = s.replace('\\', "/");
    let s = if s.contains('/') || s.starts_with('.') { s } else { s.replace('.', "/") };
    let s = s.trim_start_matches("./");
    let s = s.strip_prefix("@/").or_else(|| s.strip_prefix("~/")).unwrap_or(s);
    s.strip_prefix("src/").unwrap_or(s).trim_end_matches('/').to_string()
}

/// Resolves `.` and `..` without touching the filesystem.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn source_files(dir: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !(name.starts_with('.') || name == "node_modules" || name == "__pycache__")
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES))
        .map(|e| e.into_path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            // Tests reach into many modules without being a real dependency.
            let test = name.contains(".spec.") || name.contains(".test.") || name.starts_with("test_");
            let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            !test && (ext == "py" || JS_EXT.contains(&ext.as_str()))
        })
        .collect()
}

/// String literals after `from`, `import`, `require(` and `import(`.
fn js_specs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for kw in ["from", "import", "require(", "import("] {
        let mut rest = text;
        while let Some(i) = rest.find(kw) {
            let before = rest[..i].chars().next_back();
            rest = &rest[i + kw.len()..];
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.') {
                continue;
            }
            let t = rest.trim_start();
            let Some(q) = t.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else { continue };
            if let Some(end) = t[1..].find(q) {
                out.push(t[1..1 + end].to_string());
            }
        }
    }
    out
}

/// Dotted module paths from `import a.b` and `from a.b import c` lines (relative imports skipped).
fn python_specs(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let rest = l.strip_prefix("from ").or_else(|| l.strip_prefix("import "))?;
            let name = rest.split([' ', ',']).next()?.trim();
            (!name.is_empty() && !name.starts_with('.')).then(|| name.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_import_forms() {
        let src = r#"import { A } from '../wallet/wallet.service';
import B from "@/modules/fee";
const c = require('./local');
await import(`src/modules/kyc/x`);
import 'reflect-metadata';
const transform = 1; // not an import
"#;
        assert_eq!(
            js_specs(src),
            vec!["../wallet/wallet.service", "@/modules/fee", "reflect-metadata", "./local", "src/modules/kyc/x"]
        );
    }

    #[test]
    fn python_import_forms() {
        let src = "from app.services.billing import x\nimport app.models, os\nfrom . import y\n";
        assert_eq!(python_specs(src), vec!["app.services.billing", "app.models"]);
    }

    #[test]
    fn alias_keys_line_up() {
        assert_eq!(alias_key("src/modules/wallet"), "modules/wallet");
        assert_eq!(alias_key("@/modules/wallet/x"), "modules/wallet/x");
        assert_eq!(alias_key("app.services.billing"), "app/services/billing");
    }
}
