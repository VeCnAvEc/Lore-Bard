use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};

/// Splits `---\n<yaml>\n---\n<body>` into (yaml, body).
pub fn split(src: &str) -> Option<(&str, &str)> {
    let s = src.strip_prefix('\u{feff}').unwrap_or(src);
    let rest = s.strip_prefix("---\n").or_else(|| s.strip_prefix("---\r\n"))?;
    let mut idx = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..idx], &rest[idx + line.len()..]));
        }
        idx += line.len();
    }
    None
}

/// Parses frontmatter into `T`. Files without frontmatter yield `T::default()`.
pub fn parse<T: DeserializeOwned + Default>(src: &str) -> Result<(T, String)> {
    match split(src) {
        Some((fm, body)) => {
            let meta = if fm.trim().is_empty() {
                T::default()
            } else {
                serde_yaml::from_str(fm).context("invalid frontmatter")?
            };
            Ok((meta, body.trim_start_matches(['\r', '\n']).to_string()))
        }
        None => Ok((T::default(), src.strip_prefix('\u{feff}').unwrap_or(src).to_string())),
    }
}

pub fn render<T: Serialize>(meta: &T, body: &str) -> Result<String> {
    let yaml = serde_yaml::to_string(meta)?;
    Ok(format!("---\n{yaml}---\n\n{}", body.trim_start()))
}
