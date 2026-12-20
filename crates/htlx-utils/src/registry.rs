//! Registry Preview, translated to the Linux equivalent: dconf.
//!
//! dconf is where GNOME/GTK settings actually live, and its dump format is a
//! flat key/value pair per section — close enough to a registry file that the
//! same idea works: preview what a file would change, diff it against the
//! current state, and only then apply it.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};

use htlx_core::util;

pub type Key = String;

/// Parse `dconf dump` output into `section/key → value`.
pub fn parse(text: &str) -> BTreeMap<Key, String> {
    let mut map = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            let full = if section.is_empty() {
                key.trim().to_string()
            } else {
                format!("{}/{}", section.trim_end_matches('/'), key.trim())
            };
            map.insert(full, value.trim().to_string());
        }
    }
    map
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added(String),
    Removed(String),
    Changed { before: String, after: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub key: Key,
    pub change: Change,
}

impl DiffLine {
    pub fn render(&self) -> String {
        match &self.change {
            Change::Added(after) => format!("+ {:<52} = {after}", self.key),
            Change::Removed(before) => format!("- {:<52} = {before}", self.key),
            Change::Changed { before, after } => {
                format!("~ {:<52} {before} → {after}", self.key)
            }
        }
    }
}

/// What applying `proposed` over `current` would do.
pub fn diff(current: &BTreeMap<Key, String>, proposed: &BTreeMap<Key, String>) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    for (key, after) in proposed {
        match current.get(key) {
            None => lines.push(DiffLine {
                key: key.clone(),
                change: Change::Added(after.clone()),
            }),
            Some(before) if before != after => lines.push(DiffLine {
                key: key.clone(),
                change: Change::Changed {
                    before: before.clone(),
                    after: after.clone(),
                },
            }),
            Some(_) => {}
        }
    }
    for (key, before) in current {
        if !proposed.contains_key(key) {
            lines.push(DiffLine {
                key: key.clone(),
                change: Change::Removed(before.clone()),
            });
        }
    }
    lines.sort_by(|a, b| a.key.cmp(&b.key));
    lines
}

pub fn dump(path: &str) -> Result<String> {
    util::require_tool("dconf", "dconf")?;
    let target = if path.is_empty() { "/" } else { path };
    util::run("dconf", &["dump", target])
}

pub fn load(path: &str, body: &str) -> Result<()> {
    use std::io::Write;
    use std::process::Stdio;

    util::require_tool("dconf", "dconf")?;
    let target = if path.is_empty() { "/" } else { path };
    let mut child = std::process::Command::new("dconf")
        .args(["load", target])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("running dconf load")?;
    child
        .stdin
        .as_mut()
        .context("dconf closed its input")?
        .write_all(body.as_bytes())
        .context("writing to dconf")?;
    let status = child.wait().context("waiting for dconf")?;
    if !status.success() {
        bail!("dconf load failed with {status}");
    }
    Ok(())
}

pub enum Action {
    /// Show what a file would change, without applying it.
    Preview { file: std::path::PathBuf, path: String },
    /// Dump the current state of a path.
    Show { path: String },
    /// Apply a file.
    Apply { file: std::path::PathBuf, path: String },
}

pub fn run(action: Action) -> Result<()> {
    match action {
        Action::Show { path } => {
            print!("{}", dump(&path)?);
            Ok(())
        }
        Action::Preview { file, path } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let proposed = parse(&text);
            if proposed.is_empty() {
                println!("{} contains no keys.", file.display());
                return Ok(());
            }
            let current = parse(&dump(&path).unwrap_or_default());
            let lines = diff(&current, &proposed);
            if lines.is_empty() {
                println!("{} would change nothing.", file.display());
                return Ok(());
            }
            for line in &lines {
                println!("{}", line.render());
            }
            println!();
            println!(
                "{} change(s) in {} key(s). Apply with \
                 `htlx registry-preview --apply {} --path {}`.",
                lines.len(),
                proposed.len(),
                file.display(),
                path
            );
            Ok(())
        }
        Action::Apply { file, path } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let proposed = parse(&text);
            if proposed.is_empty() {
                bail!("{} contains no keys; refusing to load an empty file", file.display());
            }
            let before = dump(&path).unwrap_or_default();
            let backup = htlx_core::paths::cache_file(&format!(
                "dconf-backup-{}.txt",
                util::timestamp()
            ));
            std::fs::write(&backup, &before)
                .with_context(|| format!("writing {}", backup.display()))?;
            load(&path, &text)?;
            println!("Applied {} key(s). Previous values saved to {}", proposed.len(), backup.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "\
[/org/gnome/desktop/interface]
clock-format='24h'
text-scaling-factor=1.0

[/org/gnome/desktop/wm/preferences]
button-layout='appmenu:minimize,maximize,close'
";

    #[test]
    fn parses_sections_into_flat_keys() {
        let map = parse(DUMP);
        assert_eq!(
            map.get("/org/gnome/desktop/interface/clock-format").map(String::as_str),
            Some("'24h'")
        );
        assert!(map
            .keys()
            .any(|key| key.ends_with("wm/preferences/button-layout")));
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let map = parse("\n# comment\n[a]\nk=1\n");
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("a/k").unwrap(), "1");
    }

    #[test]
    fn diff_reports_additions_changes_and_removals() {
        let current = parse("[/a]\nx='1'\ny='2'\nz='3'\n");
        let proposed = parse("[/a]\nx='1'\ny='9'\nw='4'\n");
        let lines = diff(&current, &proposed);
        assert_eq!(lines.len(), 3);

        let rendered: Vec<String> = lines.iter().map(|line| line.render()).collect();
        assert!(rendered.iter().any(|line| line.starts_with("+ ") && line.contains("a/w")));
        assert!(rendered.iter().any(|line| line.starts_with("~ ") && line.contains("a/y")));
        assert!(rendered.iter().any(|line| line.starts_with("- ") && line.contains("a/z")));
    }

    #[test]
    fn identical_maps_have_no_diff() {
        let map = parse(DUMP);
        assert!(diff(&map, &map).is_empty());
    }
}
