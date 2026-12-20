//! Shortcut compilation: `"SUPER SHIFT, T"` → a Hyprland `bind` line.
//!
//! Nothing here grabs a key. `install` writes a fragment that Hyprland sources,
//! then asks Hyprland to reload — which is why shortcuts keep working when
//! `htlx` itself is not running.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use htlx_core::config::Config;
use htlx_core::paths;
use htlx_core::util;

use crate::client::Hypr;

// Hyprland modifier bits, as reported by `hyprctl binds -j`.
pub const SHIFT: u32 = 1;
pub const CAPS: u32 = 2;
pub const CTRL: u32 = 4;
pub const ALT: u32 = 8;
pub const MOD2: u32 = 16;
pub const MOD3: u32 = 32;
pub const SUPER: u32 = 64;
pub const MOD5: u32 = 128;

pub const MARKER: &str = "# HTLX keybinds (managed by `htlx binds install`) — edit with the dashboard";

/// A shortcut in Hyprland notation, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub mods: Vec<String>,
    pub key: String,
}

impl Binding {
    /// `SUPER SHIFT, T`
    pub fn to_shortcut(&self) -> String {
        if self.mods.is_empty() {
            format!(", {}", self.key)
        } else {
            format!("{}, {}", self.mods.join(" "), self.key)
        }
    }

    /// Left side of a `bind =` line: `SUPER SHIFT, T`.
    pub fn to_hypr(&self) -> String {
        format!("{}, {}", self.mods.join(" "), self.key)
    }

    /// The left side plus trailing `, ` and nothing else, for Hyprland's
    /// `bind = <mods>, <key>, <dispatcher>, <arg>` grammar.
    pub fn to_bind_prefix(&self) -> String {
        format!("{}, {}, ", self.mods.join(" "), self.key)
    }

    pub fn mask(&self) -> u32 {
        mods_to_mask(&self.mods)
    }
}

pub fn mods_to_mask(mods: &[String]) -> u32 {
    mods.iter().fold(0u32, |acc, modifier| {
        acc | match modifier.to_ascii_uppercase().as_str() {
            "SHIFT" => SHIFT,
            "CAPS" => CAPS,
            "CTRL" | "CONTROL" => CTRL,
            "ALT" | "MOD1" => ALT,
            "MOD2" => MOD2,
            "MOD3" => MOD3,
            "SUPER" | "META" | "WIN" | "MOD4" => SUPER,
            "MOD5" => MOD5,
            _ => 0,
        }
    })
}

fn canonical_modifier(raw: &str) -> Option<String> {
    let upper = raw.trim().to_ascii_uppercase();
    let canonical = match upper.as_str() {
        "SUPER" | "META" | "WIN" | "MOD4" => "SUPER",
        "SHIFT" => "SHIFT",
        "CTRL" | "CONTROL" | "STRG" => "CTRL",
        "ALT" | "MOD1" => "ALT",
        "MOD2" => "MOD2",
        "MOD3" => "MOD3",
        "MOD5" => "MOD5",
        "CAPS" | "CAPSLOCK" => "CAPS",
        _ => return None,
    };
    Some(canonical.to_string())
}

/// Normalise a key name to the xkb keysym Hyprland expects.
///
/// Hyprland hands the key to `xkb_keysym_from_name`, which is case sensitive
/// for multi-character names but not for single characters.
pub fn canonical_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let upper = trimmed.to_ascii_uppercase();
    let mapped = match upper.as_str() {
        "SPACE" => "space",
        "SLASH" => "slash",
        "PERIOD" | "DOT" => "period",
        "COMMA" => "comma",
        "SEMICOLON" => "semicolon",
        "APOSTROPHE" | "QUOTE" => "apostrophe",
        "GRAVE" | "BACKTICK" => "grave",
        "MINUS" | "DASH" => "minus",
        "EQUAL" | "EQUALS" => "equal",
        "BACKSLASH" => "backslash",
        "LEFTBRACKET" | "BRACKETLEFT" => "bracketleft",
        "RIGHTBRACKET" | "BRACKETRIGHT" => "bracketright",
        "ENTER" | "RETURN" => "Return",
        "ESC" | "ESCAPE" => "Escape",
        "TAB" => "Tab",
        "BACKSPACE" => "BackSpace",
        "DELETE" | "DEL" => "Delete",
        "INSERT" | "INS" => "Insert",
        "HOME" => "Home",
        "END" => "End",
        "PAGEUP" | "PRIOR" | "PGUP" => "Prior",
        "PAGEDOWN" | "NEXT" | "PGDN" => "Next",
        "UP" | "ARROWUP" => "Up",
        "DOWN" | "ARROWDOWN" => "Down",
        "LEFT" | "ARROWLEFT" => "Left",
        "RIGHT" | "ARROWRIGHT" => "Right",
        "PRINT" | "PRINTSCREEN" => "Print",
        "PAUSE" => "Pause",
        "MENU" => "Menu",
        other => {
            // Single characters stay as typed, upper-cased (T, 1, F1…).
            let mut chars = other.chars();
            let first = chars.next().unwrap_or(' ');
            let rest_len = chars.clone().count();
            if rest_len == 0 {
                return other.to_string();
            }
            // Function keys keep their capital F.
            if first == 'F' && chars.clone().all(|c| c.is_ascii_digit()) {
                return other.to_string();
            }
            // Anything else is passed through exactly as the user wrote it.
            return trimmed.to_string();
        }
    };
    mapped.to_string()
}

/// Parse `"SUPER SHIFT, T"`. Returns `None` for anything Hyprland would reject.
pub fn parse_shortcut(text: &str) -> Option<Binding> {
    let (mods_part, key_part) = text.split_once(',')?;
    let key = canonical_key(key_part);
    if key.is_empty() {
        return None;
    }
    // A key is a single keysym, never whitespace or another bind line.
    if key
        .chars()
        .any(|character| character.is_control() || character.is_whitespace() || matches!(character, ',' | '='))
    {
        return None;
    }
    let mut mods = Vec::new();
    for raw in mods_part.split_whitespace() {
        let modifier = canonical_modifier(raw)?;
        if !mods.contains(&modifier) {
            mods.push(modifier);
        }
    }
    Some(Binding { mods, key })
}

/// A bind as `hyprctl binds -j` reports it.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct HyprBind {
    pub modmask: u32,
    pub submap: String,
    pub key: String,
    pub dispatcher: String,
    pub arg: String,
    pub description: String,
    pub locked: bool,
    pub release: bool,
    pub repeat: bool,
}

impl HyprBind {
    pub fn describe(&self) -> String {
        let mut mask = Vec::new();
        if self.modmask & SUPER != 0 {
            mask.push("SUPER");
        }
        if self.modmask & SHIFT != 0 {
            mask.push("SHIFT");
        }
        if self.modmask & CTRL != 0 {
            mask.push("CTRL");
        }
        if self.modmask & ALT != 0 {
            mask.push("ALT");
        }
        let shortcut = if mask.is_empty() {
            format!(", {}", self.key)
        } else {
            format!("{}, {}", mask.join(" "), self.key)
        };
        if self.submap.is_empty() {
            format!("{shortcut} → {} {}", self.dispatcher, self.arg)
        } else {
            format!("{shortcut} [{}] → {} {}", self.submap, self.dispatcher, self.arg)
        }
    }

    /// Binds HTLX generated itself, which must not count as conflicts.
    pub fn is_ours(&self) -> bool {
        self.arg.contains("htlx") || self.description.contains("htlx")
    }
}

/// Everything wrong with the configured shortcuts.
#[derive(Debug, Clone)]
pub struct CheckIssue {
    pub module: String,
    pub shortcut: String,
    pub problem: String,
}

pub fn check(cfg: &Config) -> Vec<CheckIssue> {
    let mut issues = Vec::new();
    let mut seen: Vec<(u32, String, String)> = Vec::new();

    for (module, shortcut) in cfg.keybinds() {
        match parse_shortcut(&shortcut) {
            None => issues.push(CheckIssue {
                module: module.id.to_string(),
                shortcut: shortcut.clone(),
                problem: "not a shortcut: expected `MODS, KEY`, for example `SUPER SHIFT, T`".into(),
            }),
            Some(binding) => {
                let mask = binding.mask();
                let duplicate = seen
                    .iter()
                    .find(|(m, k, _)| *m == mask && *k == binding.key)
                    .map(|(_, _, id)| id.clone());
                match duplicate {
                    Some(other) => issues.push(CheckIssue {
                        module: module.id.to_string(),
                        shortcut: shortcut.clone(),
                        problem: format!("same as {other}"),
                    }),
                    None => seen.push((mask, binding.key.clone(), module.id.to_string())),
                }
            }
        }
    }
    issues
}

/// A configured shortcut that Hyprland already uses for something else.
#[derive(Debug, Clone)]
pub struct Conflict {
    pub module: String,
    pub shortcut: String,
    pub existing: String,
}

pub fn conflicts(cfg: &Config, existing: &[HyprBind]) -> Vec<Conflict> {
    let mut out = Vec::new();
    for (module, shortcut) in cfg.keybinds() {
        let Some(binding) = parse_shortcut(&shortcut) else {
            continue;
        };
        let mask = binding.mask();
        for bind in existing {
            if bind.is_ours() || !bind.submap.is_empty() {
                continue;
            }
            if bind.modmask == mask && bind.key.eq_ignore_ascii_case(&binding.key) {
                out.push(Conflict {
                    module: module.id.to_string(),
                    shortcut: shortcut.clone(),
                    existing: bind.describe(),
                });
            }
        }
    }
    out
}

/// The binary keybinds should call.
pub fn bin_command() -> String {
    std::env::var("HTLX_BIN").unwrap_or_else(|_| "htlx".to_string())
}

/// Render the fragment Hyprland sources.
pub fn generate_conf(cfg: &Config, bin: &str) -> String {
    let mut out = String::new();
    out.push_str("# Generated by htlx. Do not edit: change shortcuts in the HTLX\n");
    out.push_str("# dashboard, then run `htlx binds install`.\n");
    out.push_str("#\n");
    out.push_str("# Overlays (pickers, ruler, launcher) open fullscreen, so they need no\n");
    out.push_str("# window rules here.\n\n");

    let keybinds = cfg.keybinds();
    if keybinds.is_empty() {
        out.push_str("# No enabled module has a shortcut.\n");
        return out;
    }

    for (module, shortcut) in keybinds {
        match parse_shortcut(&shortcut) {
            Some(binding) => out.push_str(&format!(
                "bind = {}{} {} {}\n",
                binding.to_bind_prefix(),
                "exec,",
                bin,
                module.action
            )),
            None => out.push_str(&format!(
                "# skipped {}: {:?} is not a shortcut\n",
                module.id, shortcut
            )),
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub snippet: PathBuf,
    pub binds: usize,
    pub added_source: bool,
    pub backup: Option<PathBuf>,
    pub reloaded: bool,
}

fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let tmp = path.with_extension("conf.tmp");
    fs::write(&tmp, contents).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

fn quote_path(path: &Path) -> String {
    let text = path.display().to_string();
    if text.contains(' ') {
        format!("\"{text}\"")
    } else {
        text
    }
}

/// Write the fragment and make sure Hyprland sources it.
pub fn install(cfg: &Config) -> Result<InstallReport> {
    let issues = check(cfg);
    if !issues.is_empty() {
        let detail = issues
            .iter()
            .map(|i| format!("  {}: {} ({})", i.module, i.shortcut, i.problem))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("refusing to install unparsable shortcuts:\n{detail}");
    }

    let snippet = paths::hypr_snippet();
    let conf = generate_conf(cfg, &bin_command());
    let binds = conf.matches("\nbind = ").count();
    write_atomic(&snippet, &conf)?;

    let main = paths::hypr_dir().join("hyprland.conf");
    let mut added_source = false;
    let mut backup = None;

    if main.exists() {
        let existing = fs::read_to_string(&main)
            .with_context(|| format!("reading {}", main.display()))?;
        let already = existing
            .lines()
            .any(|line| line.trim_start().starts_with("source") && line.contains("htlx.conf"));
        if !already {
            let backup_path = main.with_file_name(format!(
                "hyprland.conf.htlx-backup-{}",
                util::timestamp()
            ));
            fs::copy(&main, &backup_path)
                .with_context(|| format!("backing up {}", main.display()))?;
            let mut updated = existing;
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            updated.push('\n');
            updated.push_str(MARKER);
            updated.push('\n');
            updated.push_str(&format!("source = {}\n", quote_path(&snippet)));
            write_atomic(&main, &updated)?;
            backup = Some(backup_path);
            added_source = true;
        }
    }

    let reloaded = match Hypr::connect() {
        Ok(hypr) => hypr.reload().is_ok(),
        Err(_) => false,
    };

    Ok(InstallReport {
        snippet,
        binds,
        added_source,
        backup,
        reloaded,
    })
}

/// Remove the fragment and the `source` line that pulls it in.
pub fn remove() -> Result<bool> {
    let snippet = paths::hypr_snippet();
    let mut changed = false;
    if snippet.exists() {
        fs::remove_file(&snippet)
            .with_context(|| format!("removing {}", snippet.display()))?;
        changed = true;
    }

    let main = paths::hypr_dir().join("hyprland.conf");
    if main.exists() {
        let existing = fs::read_to_string(&main)?;
        let mut kept: Vec<&str> = Vec::new();
        for line in existing.lines() {
            let trimmed = line.trim_start();
            let is_ours = trimmed == MARKER
                || (trimmed.starts_with("source") && line.contains("htlx.conf"));
            if is_ours {
                changed = true;
            } else {
                kept.push(line);
            }
        }
        if changed {
            let mut updated = kept.join("\n");
            updated.push('\n');
            write_atomic(&main, &updated)?;
        }
    }

    if changed {
        if let Ok(hypr) = Hypr::connect() {
            let _ = hypr.reload();
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_typical_shortcut() {
        let binding = parse_shortcut("SUPER SHIFT, T").unwrap();
        assert_eq!(binding.mods, vec!["SUPER", "SHIFT"]);
        assert_eq!(binding.key, "T");
        assert_eq!(binding.mask(), SUPER | SHIFT);
        assert_eq!(binding.to_shortcut(), "SUPER SHIFT, T");
        assert_eq!(binding.to_bind_prefix(), "SUPER SHIFT, T, ");
    }

    #[test]
    fn accepts_aliases_and_normalises_them() {
        let binding = parse_shortcut("mod4 control alt, t").unwrap();
        assert_eq!(binding.mods, vec!["SUPER", "CTRL", "ALT"]);
        assert_eq!(binding.key, "T");
    }

    #[test]
    fn rejects_nonsense() {
        assert!(parse_shortcut("nonsense").is_none());
        assert!(parse_shortcut("HYPER, T").is_none());
        assert!(parse_shortcut("SUPER, ").is_none());
    }

    #[test]
    fn binds_without_modifiers_are_allowed() {
        let binding = parse_shortcut(", F12").unwrap();
        assert!(binding.mods.is_empty());
        assert_eq!(binding.to_shortcut(), ", F12");
    }

    #[test]
    fn shortcut_keys_cannot_inject_extra_bind_lines() {
        assert!(parse_shortcut("SUPER, T\nbind = , X, exec, evil").is_none());
        assert!(parse_shortcut("SUPER, T U").is_none());
        assert!(parse_shortcut("SUPER, T,X").is_none());
        assert!(parse_shortcut("SUPER, T=evil").is_none());
        assert!(parse_shortcut("SUPER, T\t").is_some(), "trailing whitespace is trimmed");
    }

    #[test]
    fn key_names_are_normalised_for_xkb() {
        assert_eq!(canonical_key("SPACE"), "space");
        assert_eq!(canonical_key("space"), "space");
        assert_eq!(canonical_key("SLASH"), "slash");
        assert_eq!(canonical_key("F1"), "F1");
        assert_eq!(canonical_key("t"), "T");
        assert_eq!(canonical_key("1"), "1");
        assert_eq!(canonical_key("ESCAPE"), "Escape");
        assert_eq!(canonical_key("PageDown"), "Next");
    }

    #[test]
    fn generated_conf_has_one_bind_per_enabled_module() {
        let mut cfg = Config::with_defaults();
        cfg.set_enabled("awake", false);
        let conf = generate_conf(&cfg, "htlx");
        assert!(conf.contains("bind = SUPER, T, exec, htlx always-on-top"), "{conf}");
        assert!(!conf.contains("htlx awake"), "{conf}");
        assert!(!conf.contains("skipped"), "{conf}");
    }

    #[test]
    fn generated_conf_marks_unparsable_shortcuts_instead_of_writing_them() {
        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("awake", "garbage");
        let conf = generate_conf(&cfg, "htlx");
        assert!(conf.contains("# skipped awake"), "{conf}");
        assert!(!conf.contains("bind = garbage"));
        let issues = check(&cfg);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].module, "awake");
    }

    #[test]
    fn duplicate_shortcuts_are_reported() {
        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("awake", "SUPER, T");
        let issues = check(&cfg);
        assert!(issues.iter().any(|i| i.problem.contains("always-on-top")), "{issues:?}");
    }

    #[test]
    fn conflicts_skip_our_own_binds_and_submaps() {
        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("run", "ALT, SPACE");
        let existing = vec![
            HyprBind {
                modmask: ALT,
                key: "SPACE".into(),
                dispatcher: "exec".into(),
                arg: "htlx run".into(),
                ..Default::default()
            },
            HyprBind {
                modmask: ALT,
                key: "SPACE".into(),
                dispatcher: "exec".into(),
                arg: "rofi -show drun".into(),
                ..Default::default()
            },
        ];
        let found = conflicts(&cfg, &existing);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].existing.contains("rofi"));
    }

    #[test]
    fn installing_writes_the_fragment_and_sources_it_once() {
        let dir = std::env::temp_dir().join(format!(
            "htlx-hypr-{}-{}",
            std::process::id(),
            util::timestamp()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("hyprland.conf"),
            "monitor = , preferred, auto, 1\n",
        )
        .unwrap();
        std::env::set_var("HTLX_HYPR_DIR", &dir);

        let cfg = Config::with_defaults();
        let first = install(&cfg).unwrap();
        assert!(first.added_source);
        assert!(first.binds >= 10);
        assert!(first.backup.as_ref().map(|b| b.exists()).unwrap_or(false));
        assert!(first.snippet.exists());

        let second = install(&cfg).unwrap();
        assert!(!second.added_source, "second install must not re-add the source line");

        let text = std::fs::read_to_string(dir.join("hyprland.conf")).unwrap();
        assert_eq!(text.matches("htlx.conf").count(), 1, "{text}");

        assert!(remove().unwrap());
        let text = std::fs::read_to_string(dir.join("hyprland.conf")).unwrap();
        assert!(!text.contains("htlx.conf"), "{text}");
        assert!(!dir.join("htlx.conf").exists());

        std::env::remove_var("HTLX_HYPR_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
