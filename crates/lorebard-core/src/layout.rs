//! The graph layout people share: where each module sits on the web UI's canvas, per layout
//! direction. Lives in `graph-layout.json` at the root of the context repo, so it travels with git;
//! a browser's own drags stay in that browser and override it.
//!
//! The file is written one module per line, in id order, so a layout change reads well in a diff.

use crate::Workspace;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;

pub const FILE: &str = "graph-layout.json";
/// Layout directions the UI has: left to right, top to bottom.
pub const DIRECTIONS: &[&str] = &["LR", "TB"];
const VERSION: u32 = 1;
const MAX_MODULES: usize = 5000;
const MAX_ID: usize = 200;
/// Far beyond any canvas; keeps a broken client from writing nonsense.
const MAX_COORD: f64 = 1e7;

/// Module id → `[x, y]` of the node's top-left corner, in canvas pixels.
pub type Positions = BTreeMap<String, [i64; 2]>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphLayout {
    #[serde(default)]
    pub version: u32,
    /// Direction (`LR`, `TB`) → positions.
    #[serde(default)]
    pub layouts: BTreeMap<String, Positions>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub fn path(ws: &Workspace) -> PathBuf {
    ws.root.join(FILE)
}

/// The shared layout; empty when the project has none yet.
pub fn load(ws: &Workspace) -> Result<GraphLayout> {
    let path = path(ws);
    if !path.exists() {
        return Ok(GraphLayout::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {FILE}"))?;
    serde_json::from_str(&text).with_context(|| format!("{FILE} is not a valid layout"))
}

/// Replaces the positions of one direction; the other direction stays as it is.
pub fn save(ws: &Workspace, direction: &str, positions: &BTreeMap<String, Point>) -> Result<GraphLayout> {
    if !DIRECTIONS.contains(&direction) {
        bail!("unknown direction `{direction}`; expected one of: {}", DIRECTIONS.join(", "));
    }
    if positions.is_empty() {
        bail!("no positions to save");
    }
    if positions.len() > MAX_MODULES {
        bail!("too many modules in one layout: {}", positions.len());
    }
    let mut rounded = Positions::new();
    for (id, p) in positions {
        if id.trim().is_empty() || id.len() > MAX_ID || id.chars().any(char::is_control) {
            bail!("bad module id in the layout: `{}`", id.escape_debug());
        }
        if !(p.x.is_finite() && p.y.is_finite() && p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD) {
            bail!("bad position for `{id}`");
        }
        rounded.insert(id.clone(), [p.x.round() as i64, p.y.round() as i64]);
    }
    // A file that can't be read is replaced rather than left blocking every save.
    let mut layout = load(ws).unwrap_or_default();
    layout.version = VERSION;
    layout.layouts.insert(direction.to_string(), rounded);
    std::fs::write(path(ws), render(&layout)?)?;
    Ok(layout)
}

fn render(layout: &GraphLayout) -> Result<String> {
    let mut out = format!("{{\n  \"version\": {},\n  \"layouts\": {{\n", layout.version);
    let last_dir = layout.layouts.len().saturating_sub(1);
    for (i, (dir, positions)) in layout.layouts.iter().enumerate() {
        writeln!(out, "    {}: {{", serde_json::to_string(dir)?)?;
        let last = positions.len().saturating_sub(1);
        for (j, (id, [x, y])) in positions.iter().enumerate() {
            let comma = if j == last { "" } else { "," };
            writeln!(out, "      {}: [{x}, {y}]{comma}", serde_json::to_string(id)?)?;
        }
        writeln!(out, "    }}{}", if i == last_dir { "" } else { "," })?;
    }
    out.push_str("  }\n}\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(&tmp.path().join("ctx"), "demo", "").unwrap();
        (tmp, ws)
    }

    fn points(list: &[(&str, f64, f64)]) -> BTreeMap<String, Point> {
        list.iter().map(|(id, x, y)| (id.to_string(), Point { x: *x, y: *y })).collect()
    }

    #[test]
    fn a_project_without_a_layout_has_an_empty_one() {
        let (_tmp, ws) = fixture();
        assert_eq!(load(&ws).unwrap(), GraphLayout::default());
        assert!(!path(&ws).exists(), "reading must not create the file");
    }

    #[test]
    fn saves_one_direction_and_keeps_the_other() {
        let (_tmp, ws) = fixture();
        save(&ws, "LR", &points(&[("front/ui", 10.4, -20.6), ("back/fee", 0.0, 300.0)])).unwrap();
        save(&ws, "TB", &points(&[("back/fee", 5.0, 6.0)])).unwrap();
        // The second save of a direction replaces it whole: a module that is gone must not linger.
        let saved = save(&ws, "LR", &points(&[("back/fee", 1.0, 2.0), ("back/\"odd\"", 3.0, 4.0)])).unwrap();
        assert_eq!(load(&ws).unwrap(), saved);
        assert_eq!(
            saved.layouts["LR"],
            Positions::from([("back/fee".into(), [1, 2]), ("back/\"odd\"".into(), [3, 4])])
        );
        assert_eq!(saved.layouts["TB"], Positions::from([("back/fee".into(), [5, 6])]));
        let text = std::fs::read_to_string(path(&ws)).unwrap();
        assert_eq!(
            text,
            r#"{
  "version": 1,
  "layouts": {
    "LR": {
      "back/\"odd\"": [3, 4],
      "back/fee": [1, 2]
    },
    "TB": {
      "back/fee": [5, 6]
    }
  }
}
"#
        );
    }

    #[test]
    fn rounds_positions_and_rejects_bad_input() {
        let (_tmp, ws) = fixture();
        let saved = save(&ws, "LR", &points(&[("a/b", 10.5, -20.4)])).unwrap();
        assert_eq!(saved.layouts["LR"]["a/b"], [11, -20]);
        for (dir, list) in [
            ("XX", points(&[("a/b", 0.0, 0.0)])),
            ("LR", points(&[])),
            ("LR", points(&[("", 0.0, 0.0)])),
            ("LR", points(&[("a/b", f64::NAN, 0.0)])),
            ("LR", points(&[("a/b", 0.0, 1e12)])),
            ("LR", points(&[("a\nb", 0.0, 0.0)])),
        ] {
            assert!(save(&ws, dir, &list).is_err(), "{dir} {list:?}");
        }
        assert_eq!(load(&ws).unwrap(), saved, "a rejected save leaves the file alone");
    }

    #[test]
    fn an_unreadable_file_is_an_error_to_read_and_is_replaced_on_save() {
        let (_tmp, ws) = fixture();
        std::fs::write(path(&ws), "not json").unwrap();
        assert!(load(&ws).is_err());
        let saved = save(&ws, "TB", &points(&[("a/b", 1.0, 1.0)])).unwrap();
        assert_eq!(load(&ws).unwrap(), saved);
    }
}
