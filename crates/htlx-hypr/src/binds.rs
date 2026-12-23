//! Shortcut compilation: `"SUPER SHIFT, T"` → a Hyprland `bind` line, or an
//! `hl.bind("SUPER + SHIFT + T", ...)` call on Hyprland's Lua config (0.55+).
//!
//! Nothing here grabs a key. `install` writes a fragment that Hyprland loads
//! (`htlx.conf` via `source =`, or `htlx.lua` from a marker block at the end of
//! `hyprland.lua`), then asks Hyprland to reload — which is why shortcuts keep working when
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

pub const MARKER: &str =
    "# HTLX keybinds (managed by `htlx binds install`) — edit with the dashboard";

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
    if key.chars().any(|character| {
        character.is_control() || character.is_whitespace() || matches!(character, ',' | '=')
    }) {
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
            format!(
                "{shortcut} [{}] → {} {}",
                self.submap, self.dispatcher, self.arg
            )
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
                problem: "not a shortcut: expected `MODS, KEY`, for example `SUPER SHIFT, T`"
                    .into(),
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

/// Which configuration language the running Hyprland reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFormat {
    /// `hyprland.conf` and `source = ` lines (Hyprland before 0.55).
    Hyprlang,
    /// `hyprland.lua` (Hyprland 0.55+, Omarchy 4). `.conf` files are not read.
    Lua,
}

/// The Lua entry point Hyprland 0.55+ reads instead of `hyprland.conf`.
pub fn lua_main(dir: &Path) -> PathBuf {
    dir.join("hyprland.lua")
}

/// The generated Lua keybind module.
pub fn lua_snippet(dir: &Path) -> PathBuf {
    dir.join("htlx.lua")
}

/// Pick the format from what is on disk and the running compositor's version.
///
/// A `hyprland.lua` always wins: Hyprland 0.55+ reads it and ignores `.conf`.
/// Without either file, a 0.55+ compositor is assumed to want Lua.
pub fn format_for(has_lua: bool, has_conf: bool, version: Option<(u32, u32)>) -> ConfigFormat {
    if has_lua {
        return ConfigFormat::Lua;
    }
    let lua_era = version.map(|v| v >= (0, 55)).unwrap_or(false);
    if !has_conf && lua_era {
        ConfigFormat::Lua
    } else {
        ConfigFormat::Hyprlang
    }
}

pub fn detect_format(dir: &Path, version: Option<(u32, u32)>) -> ConfigFormat {
    format_for(
        lua_main(dir).exists(),
        dir.join("hyprland.conf").exists(),
        version,
    )
}

/// `SUPER + SHIFT + Z`, the key string `hl.bind` takes.
pub fn lua_combo(binding: &Binding) -> String {
    let mut parts: Vec<&str> = binding.mods.iter().map(String::as_str).collect();
    parts.push(&binding.key);
    parts.join(" + ")
}

/// A Lua double-quoted string literal.
pub fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// `hl.dsp.exec_cmd` runs its argument through `sh -c`, so a binary path
/// with spaces or shell characters is single-quoted.
pub fn shell_word(text: &str) -> String {
    let safe = !text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '/' | '.' | '_' | '-' | '+' | ':' | '@' | '%' | ',')
        });
    if safe {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub const LUA_HEADER: &str =
    "-- Generated by htlx. Do not edit: change shortcuts in the HTLX dashboard, then run `htlx binds install`.";

/// Render `htlx.lua`. Modules listed in `skipped` are written as comments.
pub fn generate_lua(cfg: &Config, bin: &str, skipped: &[Conflict]) -> String {
    let mut out = String::new();
    out.push_str(LUA_HEADER);
    out.push('\n');
    out.push_str("--\n");
    out.push_str("-- Plain Hyprland Lua API (0.55+); loaded from hyprland.lua between the\n");
    out.push_str("-- `-- >>> htlx >>>` markers. Remove with `htlx binds remove`.\n\n");

    let keybinds = cfg.keybinds();
    if keybinds.is_empty() {
        out.push_str("-- No enabled module has a shortcut.\n");
        return out;
    }

    let exe = shell_word(bin);
    for (module, shortcut) in keybinds {
        let Some(binding) = parse_shortcut(&shortcut) else {
            out.push_str(&format!(
                "-- skipped {}: {:?} is not a shortcut\n",
                module.id,
                shortcut.replace('\n', " ")
            ));
            continue;
        };
        let combo = lua_combo(&binding);
        let clash: Vec<&Conflict> = skipped.iter().filter(|c| c.module == module.id).collect();
        if !clash.is_empty() {
            let with = clash
                .iter()
                .map(|c| c.existing.replace('\n', " "))
                .collect::<Vec<_>>()
                .join("; ");
            out.push_str(&format!(
                "-- skipped {}: {} is already bound ({}); `htlx binds install --force` binds it anyway\n",
                module.id, combo, with
            ));
            continue;
        }
        let command = format!("{exe} {}", module.action);
        out.push_str(&format!(
            "hl.bind({}, hl.dsp.exec_cmd({}), {{ description = {} }})\n",
            lua_string(&combo),
            lua_string(&command),
            lua_string(&format!("htlx: {}", module.id)),
        ));
    }
    out
}

/// `hyprctl binds -j` output.
pub fn parse_binds_json(raw: &str) -> Vec<HyprBind> {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    }
}

/// `hyprctl configerrors -j` output, without the empty entries Hyprland pads it with.
pub fn parse_config_errors(raw: &str) -> Vec<String> {
    let lines: Vec<String> = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        _ => raw.lines().map(str::to_string).collect(),
    };
    lines
        .into_iter()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

pub const LUA_BEGIN: &str = "-- >>> htlx >>>";
pub const LUA_END: &str = "-- <<< htlx <<<";

/// The line that loads `htlx.lua` from `hyprland.lua`.
///
/// Omarchy's bootstrap puts `~/.config` on `package.path` and loads its
/// modules as `require("hypr.<name>")`; when `hyprland.lua` follows that
/// convention, so do we. Anything else gets a `dofile` with the full path,
/// which needs no `package.path` setup.
pub fn lua_hook_line(main_text: &str, dir: &Path, home: Option<&Path>) -> String {
    lua_hook_line_for(main_text, dir, home, "htlx")
}

/// [`lua_hook_line`] for any generated module `<module>.lua` in `dir`.
pub fn lua_hook_line_for(main_text: &str, dir: &Path, home: Option<&Path>, module: &str) -> String {
    let default_dir = home.map(|h| h.join(".config").join("hypr"));
    let in_default = default_dir.as_deref() == Some(dir);
    let uses_hypr_modules = main_text.lines().any(|line| {
        let code = line.split("--").next().unwrap_or("");
        code.contains("require(\"hypr.")
            || code.contains("require('hypr.")
            || code.contains("require \"hypr.")
    });
    if in_default && uses_hypr_modules {
        format!("require({})", lua_string(&format!("hypr.{module}")))
    } else if in_default {
        format!(
            "dofile(os.getenv(\"HOME\") .. {})",
            lua_string(&format!("/.config/hypr/{module}.lua"))
        )
    } else {
        format!(
            "dofile({})",
            lua_string(&dir.join(format!("{module}.lua")).display().to_string())
        )
    }
}

fn lua_block(hook: &str) -> String {
    format!(
        "{LUA_BEGIN}\n-- HyprToys keybinds, managed by `htlx binds install` (`htlx binds remove` takes this out)\n{hook}\n{LUA_END}\n"
    )
}

/// Find a `begin` … `end` marker block as a byte range covering whole lines.
fn find_marked_block(
    text: &str,
    begin_marker: &str,
    end_marker: &str,
) -> Result<Option<(usize, usize)>> {
    let mut offset = 0;
    let mut begin = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == begin_marker && begin.is_none() {
            begin = Some(offset);
        } else if trimmed == end_marker {
            if let Some(start) = begin {
                return Ok(Some((start, offset + line.len())));
            }
        }
        offset += line.len();
    }
    if begin.is_some() {
        bail!("hyprland.lua has `{begin_marker}` without `{end_marker}`: fix or delete that block by hand");
    }
    Ok(None)
}

/// Put the block that loads `htlx.lua` at the end of `hyprland.lua`, or
/// refresh it in place. `None` means the text already has exactly this block.
pub fn upsert_lua_block(text: &str, hook: &str) -> Result<Option<String>> {
    upsert_marked_block(text, LUA_BEGIN, LUA_END, &lua_block(hook))
}

/// Put `block` (which starts with `begin_marker` and ends with `end_marker`)
/// at the end of `text`, or refresh the existing one in place. `None` means
/// the text already has exactly this block.
pub fn upsert_marked_block(
    text: &str,
    begin_marker: &str,
    end_marker: &str,
    block: &str,
) -> Result<Option<String>> {
    match find_marked_block(text, begin_marker, end_marker)? {
        Some((start, end)) => {
            if text[start..end].trim_end() == block.trim_end() {
                return Ok(None);
            }
            let mut updated = String::with_capacity(text.len());
            updated.push_str(&text[..start]);
            updated.push_str(block);
            updated.push_str(&text[end..]);
            Ok(Some(updated))
        }
        None => {
            let mut updated = text.to_string();
            if !updated.is_empty() && !updated.ends_with('\n') {
                updated.push('\n');
            }
            if !updated.is_empty() && !updated.ends_with("\n\n") {
                updated.push('\n');
            }
            updated.push_str(block);
            Ok(Some(updated))
        }
    }
}

/// Take our block out of `hyprland.lua`. `None` means there was none.
pub fn remove_lua_block(text: &str) -> Result<Option<String>> {
    remove_marked_block(text, LUA_BEGIN, LUA_END)
}

/// Take a `begin` … `end` marker block out of `text`. `None` means there was none.
pub fn remove_marked_block(
    text: &str,
    begin_marker: &str,
    end_marker: &str,
) -> Result<Option<String>> {
    let Some((start, end)) = find_marked_block(text, begin_marker, end_marker)? else {
        return Ok(None);
    };
    let mut head = text[..start].to_string();
    let tail = &text[end..];
    // Drop the blank line `upsert_marked_block` put in front of the block,
    // unless the text after it starts a paragraph of its own.
    if head.ends_with("\n\n")
        && (tail.is_empty() || tail.starts_with('\n') || tail.starts_with("-- >>> "))
    {
        head.pop();
    }
    head.push_str(tail);
    Ok(Some(head))
}

/// Other Lua files in the Hyprland directory that bind `htlx` commands
/// themselves (a hand-written block, say). Those would fire twice.
pub fn other_htlx_bind_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    let ours = lua_snippet(dir);
    // Keyboard Manager's remaps run `wtype`, not htlx; never a duplicate.
    let remaps = dir.join("htlx-remaps.lua");
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path == ours
            || path == remaps
            || path.extension().and_then(|e| e.to_str()) != Some("lua")
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if lua_text_binds_htlx(&text) {
            found.push(path);
        }
    }
    found
}

/// Whether Lua source (outside comments) binds something that runs htlx.
pub fn lua_text_binds_htlx(text: &str) -> bool {
    text.lines().any(|line| {
        let code = line.split("--").next().unwrap_or("").to_ascii_lowercase();
        code.contains("bind(") && code.contains("htlx")
    })
}

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Bind shortcuts even when Hyprland already uses them (Lua mode).
    pub force: bool,
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub format: ConfigFormat,
    /// The file written: `htlx.conf` or `htlx.lua`.
    pub snippet: PathBuf,
    pub binds: usize,
    /// A `source =` line (hyprlang) or the marker block (Lua) was added.
    pub added_source: bool,
    pub backup: Option<PathBuf>,
    pub reloaded: bool,
    /// Shortcuts left out because Hyprland already binds them (Lua mode).
    pub skipped: Vec<Conflict>,
    /// Lua mode only: whether live binds could be read for the conflict check.
    pub conflicts_checked: bool,
    /// An old `htlx.conf` that Hyprland no longer reads.
    pub ignored_conf: Option<PathBuf>,
    /// Other Lua files that bind htlx commands too.
    pub duplicate_sources: Vec<PathBuf>,
    /// `hyprctl configerrors` after the reload.
    pub config_errors: Vec<String>,
}

pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    // Write through a symlink (dotfile managers) instead of replacing it.
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(path).with_context(|| format!("resolving {}", path.display()))?
        }
        _ => path.to_path_buf(),
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut tmp_name = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    tmp_name.push(".htlx-tmp");
    let tmp = target.with_file_name(tmp_name);
    fs::write(&tmp, contents).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, &target).with_context(|| format!("replacing {}", target.display()))?;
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

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// Write the fragment and make sure Hyprland loads it.
pub fn install(cfg: &Config) -> Result<InstallReport> {
    install_with(cfg, &InstallOptions::default())
}

pub fn install_with(cfg: &Config, opts: &InstallOptions) -> Result<InstallReport> {
    let issues = check(cfg);
    if !issues.is_empty() {
        let detail = issues
            .iter()
            .map(|i| format!("  {}: {} ({})", i.module, i.shortcut, i.problem))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("refusing to install unparsable shortcuts:\n{detail}");
    }

    let dir = paths::hypr_dir();
    let hypr = Hypr::connect().ok();
    let version = hypr.as_ref().and_then(|h| h.version());

    let mut report = match detect_format(&dir, version) {
        ConfigFormat::Hyprlang => install_conf_in(&dir, cfg, &bin_command())?,
        ConfigFormat::Lua => {
            let live = if opts.force {
                None
            } else {
                hypr.as_ref().and_then(|h| h.binds().ok())
            };
            let mut report = install_lua_in(
                &dir,
                cfg,
                &bin_command(),
                live.as_deref(),
                home_dir().as_deref(),
            )?;
            report.conflicts_checked = opts.force || live.is_some();
            report
        }
    };

    if let Some(hypr) = &hypr {
        report.reloaded = hypr.reload().is_ok();
        if report.reloaded {
            if let Ok(raw) = hypr.cmd("j/configerrors") {
                report.config_errors = parse_config_errors(&raw);
            }
        }
    }
    Ok(report)
}

/// The hyprlang path: `htlx.conf` plus a `source =` line in `hyprland.conf`.
fn install_conf_in(dir: &Path, cfg: &Config, bin: &str) -> Result<InstallReport> {
    let snippet = dir.join("htlx.conf");
    let conf = generate_conf(cfg, bin);
    let binds = conf.matches("\nbind = ").count();
    write_atomic(&snippet, &conf)?;

    let main = dir.join("hyprland.conf");
    let mut added_source = false;
    let mut backup = None;

    if main.exists() {
        let existing =
            fs::read_to_string(&main).with_context(|| format!("reading {}", main.display()))?;
        let already = existing
            .lines()
            .any(|line| line.trim_start().starts_with("source") && line.contains("htlx.conf"));
        if !already {
            let backup_path =
                main.with_file_name(format!("hyprland.conf.htlx-backup-{}", util::timestamp()));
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

    Ok(InstallReport {
        format: ConfigFormat::Hyprlang,
        snippet,
        binds,
        added_source,
        backup,
        reloaded: false,
        skipped: Vec::new(),
        conflicts_checked: false,
        ignored_conf: None,
        duplicate_sources: Vec::new(),
        config_errors: Vec::new(),
    })
}

/// The Lua path: `htlx.lua` plus a marker block at the end of `hyprland.lua`.
///
/// `live` is what `hyprctl binds -j` reported; shortcuts it already uses are
/// left out (`None` skips the check, which is what `--force` does). Nothing
/// here talks to Hyprland, so it is testable against a temporary directory.
pub fn install_lua_in(
    dir: &Path,
    cfg: &Config,
    bin: &str,
    live: Option<&[HyprBind]>,
    home: Option<&Path>,
) -> Result<InstallReport> {
    let skipped = live.map(|binds| conflicts(cfg, binds)).unwrap_or_default();
    let snippet = lua_snippet(dir);
    let lua = generate_lua(cfg, bin, &skipped);
    let binds = lua
        .lines()
        .filter(|line| line.starts_with("hl.bind("))
        .count();
    write_atomic(&snippet, &lua)?;

    let main = lua_main(dir);
    let mut added_source = false;
    let mut backup = None;
    if main.exists() {
        let existing =
            fs::read_to_string(&main).with_context(|| format!("reading {}", main.display()))?;
        let hook = lua_hook_line(&existing, dir, home);
        if let Some(updated) = upsert_lua_block(&existing, &hook)? {
            let backup_path = main.with_file_name("hyprland.lua.htlx-backup");
            // Keep the oldest copy: that is the one without any HTLX block.
            if !backup_path.exists() {
                fs::copy(&main, &backup_path)
                    .with_context(|| format!("backing up {}", main.display()))?;
            }
            backup = Some(backup_path);
            write_atomic(&main, &updated)?;
            added_source = true;
        }
    }

    let old_conf = dir.join("htlx.conf");
    Ok(InstallReport {
        format: ConfigFormat::Lua,
        snippet,
        binds,
        added_source,
        backup,
        reloaded: false,
        skipped,
        conflicts_checked: live.is_some(),
        ignored_conf: old_conf.exists().then_some(old_conf),
        duplicate_sources: other_htlx_bind_files(dir),
        config_errors: Vec::new(),
    })
}

/// Remove what `install` added, in either format: the fragment files, the
/// `source` line in `hyprland.conf` and the marker block in `hyprland.lua`.
pub fn remove() -> Result<bool> {
    let changed = remove_in(&paths::hypr_dir())?;
    if changed {
        if let Ok(hypr) = Hypr::connect() {
            let _ = hypr.reload();
        }
    }
    Ok(changed)
}

pub fn remove_in(dir: &Path) -> Result<bool> {
    let mut changed = false;
    for snippet in [dir.join("htlx.conf"), lua_snippet(dir)] {
        if snippet.exists() {
            fs::remove_file(&snippet).with_context(|| format!("removing {}", snippet.display()))?;
            changed = true;
        }
    }

    let main = dir.join("hyprland.conf");
    if main.exists() {
        let existing = fs::read_to_string(&main)?;
        let mut kept: Vec<&str> = Vec::new();
        let mut touched = false;
        for line in existing.lines() {
            let trimmed = line.trim_start();
            let is_ours =
                trimmed == MARKER || (trimmed.starts_with("source") && line.contains("htlx.conf"));
            if is_ours {
                touched = true;
            } else {
                kept.push(line);
            }
        }
        if touched {
            let mut updated = kept.join("\n");
            updated.push('\n');
            write_atomic(&main, &updated)?;
            changed = true;
        }
    }

    let main = lua_main(dir);
    if main.exists() {
        let existing = fs::read_to_string(&main)?;
        if let Some(updated) = remove_lua_block(&existing)? {
            write_atomic(&main, &updated)?;
            changed = true;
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
        assert!(
            parse_shortcut("SUPER, T\t").is_some(),
            "trailing whitespace is trimmed"
        );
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
        assert!(
            conf.contains("bind = SUPER, T, exec, htlx always-on-top"),
            "{conf}"
        );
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
        assert!(
            issues.iter().any(|i| i.problem.contains("always-on-top")),
            "{issues:?}"
        );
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
        assert!(
            !second.added_source,
            "second install must not re-add the source line"
        );

        let text = std::fs::read_to_string(dir.join("hyprland.conf")).unwrap();
        assert_eq!(text.matches("htlx.conf").count(), 1, "{text}");

        assert!(remove().unwrap());
        let text = std::fs::read_to_string(dir.join("hyprland.conf")).unwrap();
        assert!(!text.contains("htlx.conf"), "{text}");
        assert!(!dir.join("htlx.conf").exists());

        std::env::remove_var("HTLX_HYPR_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "htlx-lua-{tag}-{}-{}",
            std::process::id(),
            util::timestamp()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const OMARCHY_LUA: &str = "dofile((os.getenv(\"OMARCHY_PATH\") or \"/usr/share/omarchy\") .. \"/default/hypr/bootstrap.lua\")\n\nrequire(\"default.hypr.omarchy\")\nrequire(\"hypr.monitors\")\nrequire(\"hypr.bindings\")\nrequire(\"default.hypr.toggles\")\n";

    // A trimmed `hyprctl binds -j` from Omarchy 4 (Lua config).
    const SAMPLE_BINDS_JSON: &str = r#"[
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,"has_description":true,"modmask":64,"submap":"","submap_universal":"false","key":"R","keycode":0,"catch_all":false,"description":"Launch apps","dispatcher":"exec","arg":"omarchy-launch-walker"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,"has_description":true,"modmask":65,"submap":"","key":"c","keycode":0,"catch_all":false,"description":"Color picker","dispatcher":"exec","arg":"hyprpicker -a"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,"has_description":true,"modmask":64,"submap":"","key":"slash","keycode":0,"catch_all":false,"description":"htlx: shortcut-guide","dispatcher":"exec","arg":"/home/u/Apps/htlx-x86_64.AppImage shortcut-guide"},
      {"locked":false,"mouse":false,"release":false,"repeat":false,"longPress":false,"non_consuming":false,"has_description":false,"modmask":65,"submap":"resize","key":"Z","keycode":0,"catch_all":false,"description":"","dispatcher":"exec","arg":"foo"},
      {"modmask":"not a number"}
    ]"#;

    #[test]
    fn format_detection_prefers_lua() {
        assert_eq!(format_for(true, true, Some((0, 50))), ConfigFormat::Lua);
        assert_eq!(format_for(true, false, None), ConfigFormat::Lua);
        assert_eq!(
            format_for(false, true, Some((0, 57))),
            ConfigFormat::Hyprlang
        );
        assert_eq!(format_for(false, false, Some((0, 55))), ConfigFormat::Lua);
        assert_eq!(
            format_for(false, false, Some((0, 54))),
            ConfigFormat::Hyprlang
        );
        assert_eq!(format_for(false, false, Some((1, 0))), ConfigFormat::Lua);
        assert_eq!(format_for(false, false, None), ConfigFormat::Hyprlang);

        let dir = temp_dir("detect");
        assert_eq!(detect_format(&dir, None), ConfigFormat::Hyprlang);
        std::fs::write(dir.join("hyprland.conf"), "").unwrap();
        assert_eq!(detect_format(&dir, None), ConfigFormat::Hyprlang);
        std::fs::write(dir.join("hyprland.lua"), "").unwrap();
        assert_eq!(detect_format(&dir, None), ConfigFormat::Lua);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_combos_join_with_plus() {
        let combo = |text: &str| lua_combo(&parse_shortcut(text).unwrap());
        assert_eq!(combo("SUPER SHIFT, Z"), "SUPER + SHIFT + Z");
        assert_eq!(combo("SUPER, R"), "SUPER + R");
        assert_eq!(combo("SUPER CTRL, SLASH"), "SUPER + CTRL + slash");
        assert_eq!(combo("mod4 control alt, t"), "SUPER + CTRL + ALT + T");
        assert_eq!(combo(", F12"), "F12");
        assert_eq!(combo("ALT, SPACE"), "ALT + space");
    }

    #[test]
    fn lua_strings_are_escaped() {
        assert_eq!(lua_string("plain"), "\"plain\"");
        assert_eq!(lua_string("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(shell_word("/opt/htlx/htlx"), "/opt/htlx/htlx");
        assert_eq!(
            shell_word("/home/u/My Apps/htlx.AppImage"),
            "'/home/u/My Apps/htlx.AppImage'"
        );
        assert_eq!(shell_word("/tmp/it's"), "'/tmp/it'\\''s'");
    }

    #[test]
    fn generated_lua_uses_plain_hl_bind() {
        let mut cfg = Config::with_defaults();
        cfg.set_enabled("awake", false);
        let lua = generate_lua(&cfg, "/home/u/htlx-x86_64.AppImage", &[]);
        assert!(lua.starts_with(LUA_HEADER), "{lua}");
        assert!(
            lua.contains("hl.bind(\"SUPER + SHIFT + Z\", hl.dsp.exec_cmd(\"/home/u/htlx-x86_64.AppImage fancy-zones\"), { description = \"htlx: fancy-zones\" })"),
            "{lua}"
        );
        assert!(lua.contains("hl.bind(\"SUPER + T\", hl.dsp.exec_cmd(\"/home/u/htlx-x86_64.AppImage always-on-top\")"), "{lua}");
        assert!(lua.contains("hl.bind(\"SUPER + slash\""), "{lua}");
        assert!(!lua.contains("awake"), "{lua}");
        assert!(!lua.contains("unbind"), "{lua}");
        assert!(!lua.contains("bind = "), "{lua}");
        // Every non-comment line is a bind call.
        for line in lua.lines() {
            assert!(
                line.is_empty() || line.starts_with("--") || line.starts_with("hl.bind("),
                "{line}"
            );
        }
    }

    #[test]
    fn generated_lua_comments_out_skipped_and_invalid_shortcuts() {
        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("awake", "garbage");
        let skipped = vec![Conflict {
            module: "run".into(),
            shortcut: "SUPER, R".into(),
            existing: "SUPER, R → exec omarchy-launch-walker".into(),
        }];
        let lua = generate_lua(&cfg, "htlx", &skipped);
        assert!(lua.contains("-- skipped awake"), "{lua}");
        assert!(
            lua.contains("-- skipped run: SUPER + R is already bound"),
            "{lua}"
        );
        assert!(!lua.contains("hl.bind(\"SUPER + R\""), "{lua}");
        assert!(
            !lua.lines()
                .any(|l| l.starts_with("hl.bind(") && l.contains("garbage")),
            "{lua}"
        );
    }

    #[test]
    fn hyprctl_binds_json_is_parsed() {
        let binds = parse_binds_json(SAMPLE_BINDS_JSON);
        assert_eq!(binds.len(), 4, "the malformed entry is dropped");
        assert_eq!(binds[0].modmask, SUPER);
        assert_eq!(binds[0].key, "R");
        assert_eq!(binds[1].modmask, SUPER | SHIFT);
        assert!(binds[2].is_ours());
        assert_eq!(binds[3].submap, "resize");
        assert!(parse_binds_json("not json").is_empty());
        assert!(parse_binds_json("{}").is_empty());
    }

    #[test]
    fn conflicts_against_live_binds_match_mask_and_key_case_insensitively() {
        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("run", "SUPER, R");
        cfg.set_shortcut("color-picker", "SUPER SHIFT, C");
        cfg.set_shortcut("shortcut-guide", "SUPER, SLASH");
        cfg.set_shortcut("fancy-zones", "SUPER SHIFT, Z");
        let live = parse_binds_json(SAMPLE_BINDS_JSON);
        let found = conflicts(&cfg, &live);
        let modules: Vec<&str> = found.iter().map(|c| c.module.as_str()).collect();
        assert!(modules.contains(&"run"), "{found:?}");
        assert!(
            modules.contains(&"color-picker"),
            "lower-case `c` still matches C: {found:?}"
        );
        assert!(
            !modules.contains(&"shortcut-guide"),
            "our own bind is not a conflict: {found:?}"
        );
        assert!(
            !modules.contains(&"fancy-zones"),
            "submap binds are not conflicts: {found:?}"
        );
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn config_errors_drop_padding() {
        assert!(parse_config_errors("[\"\"]").is_empty());
        assert!(parse_config_errors("[]").is_empty());
        assert_eq!(
            parse_config_errors("[\"htlx.lua:3: bad bind\", \"\"]"),
            vec!["htlx.lua:3: bad bind".to_string()]
        );
        assert_eq!(
            parse_config_errors("plain text error\n\n"),
            vec!["plain text error".to_string()]
        );
    }

    #[test]
    fn hook_line_follows_the_config_convention() {
        let home = Path::new("/home/u");
        let default_dir = Path::new("/home/u/.config/hypr");
        assert_eq!(
            lua_hook_line(OMARCHY_LUA, default_dir, Some(home)),
            "require(\"hypr.htlx\")"
        );
        assert_eq!(
            lua_hook_line(
                "hl.bind(\"SUPER + Q\", hl.dsp.exec_cmd(\"kitty\"))\n",
                default_dir,
                Some(home)
            ),
            "dofile(os.getenv(\"HOME\") .. \"/.config/hypr/htlx.lua\")"
        );
        // A commented-out require does not count.
        assert!(
            lua_hook_line("-- require(\"hypr.bindings\")\n", default_dir, Some(home))
                .starts_with("dofile(")
        );
        // XDG_CONFIG_HOME elsewhere: Omarchy's ~/.config root would not find it.
        assert_eq!(
            lua_hook_line(OMARCHY_LUA, Path::new("/srv/cfg/hypr"), Some(home)),
            "dofile(\"/srv/cfg/hypr/htlx.lua\")"
        );
    }

    #[test]
    fn marker_block_insertion_is_idempotent_and_removable() {
        let hook = "require(\"hypr.htlx\")";
        let first = upsert_lua_block(OMARCHY_LUA, hook).unwrap().unwrap();
        assert!(first.starts_with(OMARCHY_LUA));
        assert!(
            first.trim_end().ends_with(LUA_END),
            "block goes last: {first}"
        );
        assert_eq!(first.matches(LUA_BEGIN).count(), 1);
        assert_eq!(first.matches(hook).count(), 1);

        assert!(
            upsert_lua_block(&first, hook).unwrap().is_none(),
            "second insert is a no-op"
        );

        // A different hook replaces the block in place rather than adding one.
        let other = "dofile(\"/x/htlx.lua\")";
        let replaced = upsert_lua_block(&first, other).unwrap().unwrap();
        assert_eq!(replaced.matches(LUA_BEGIN).count(), 1);
        assert!(replaced.contains(other) && !replaced.contains(hook));

        // User lines after the block survive a refresh.
        let with_tail = format!("{first}require(\"hypr.extra\")\n");
        let refreshed = upsert_lua_block(&with_tail, other).unwrap().unwrap();
        assert!(
            refreshed.ends_with("require(\"hypr.extra\")\n"),
            "{refreshed}"
        );

        let removed = remove_lua_block(&first).unwrap().unwrap();
        assert_eq!(removed, OMARCHY_LUA, "removal restores the original text");
        assert!(remove_lua_block(&removed).unwrap().is_none());

        // No trailing newline in the original.
        let bare = "require(\"hypr.bindings\")";
        let added = upsert_lua_block(bare, hook).unwrap().unwrap();
        assert!(
            added.starts_with("require(\"hypr.bindings\")\n\n-- >>> htlx >>>"),
            "{added}"
        );

        // An unterminated block is refused rather than guessed at.
        let broken = format!("{OMARCHY_LUA}{LUA_BEGIN}\n{hook}\n");
        assert!(upsert_lua_block(&broken, hook).is_err());
        assert!(remove_lua_block(&broken).is_err());
    }

    #[test]
    fn duplicate_htlx_binds_in_other_lua_files_are_found() {
        assert!(lua_text_binds_htlx(
            "-- >>> HTLX (HyprToys) binds >>>\nhl.bind(\"SUPER + R\", hl.dsp.exec_cmd(\"/home/u/htlx-x86_64.AppImage run\"))\n"
        ));
        assert!(lua_text_binds_htlx(
            "o.bind(\"SUPER + T\", \"Pin\", \"htlx always-on-top\")\n"
        ));
        assert!(!lua_text_binds_htlx(
            "-- hl.bind(\"SUPER + R\", hl.dsp.exec_cmd(\"htlx run\"))\n"
        ));
        assert!(!lua_text_binds_htlx("require(\"hypr.htlx\")\n"));
    }

    #[test]
    fn lua_install_writes_module_hooks_it_once_and_removes_cleanly() {
        let home = temp_dir("home");
        let dir = home.join(".config").join("hypr");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hyprland.lua"), OMARCHY_LUA).unwrap();
        std::fs::write(
            dir.join("htlx.conf"),
            "bind = SUPER, T, exec, htlx always-on-top\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("bindings.lua"),
            "-- >>> HTLX (HyprToys) binds >>>\nhl.bind(\"SUPER + T\", hl.dsp.exec_cmd(\"/a/htlx-x86_64.AppImage always-on-top\"))\n",
        )
        .unwrap();

        let mut cfg = Config::with_defaults();
        cfg.set_shortcut("run", "SUPER, R");
        let live = parse_binds_json(SAMPLE_BINDS_JSON);
        let report = install_lua_in(
            &dir,
            &cfg,
            "/a/htlx-x86_64.AppImage",
            Some(&live),
            Some(&home),
        )
        .unwrap();
        assert_eq!(report.format, ConfigFormat::Lua);
        assert!(report.added_source);
        assert!(report.conflicts_checked);
        assert!(
            report.skipped.iter().any(|c| c.module == "run"),
            "{:?}",
            report.skipped
        );
        assert_eq!(
            report.ignored_conf.as_deref(),
            Some(dir.join("htlx.conf").as_path())
        );
        assert_eq!(report.duplicate_sources, vec![dir.join("bindings.lua")]);
        assert!(report.binds >= 5, "{}", report.binds);
        let backup = dir.join("hyprland.lua.htlx-backup");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), OMARCHY_LUA);

        let lua = std::fs::read_to_string(dir.join("htlx.lua")).unwrap();
        assert!(!lua.contains("hl.bind(\"SUPER + R\""), "{lua}");
        assert!(lua.contains("-- skipped run"), "{lua}");
        let main = std::fs::read_to_string(dir.join("hyprland.lua")).unwrap();
        assert!(main.contains("require(\"hypr.htlx\")"), "{main}");

        // Forced: no live binds, so nothing is skipped. The hook stays single.
        let forced =
            install_lua_in(&dir, &cfg, "/a/htlx-x86_64.AppImage", None, Some(&home)).unwrap();
        assert!(!forced.added_source);
        assert!(forced.skipped.is_empty());
        assert_eq!(forced.binds, report.binds + report.skipped.len());
        let main = std::fs::read_to_string(dir.join("hyprland.lua")).unwrap();
        assert_eq!(main.matches(LUA_BEGIN).count(), 1, "{main}");
        assert!(std::fs::read_to_string(dir.join("htlx.lua"))
            .unwrap()
            .contains("hl.bind(\"SUPER + R\""));

        assert!(remove_in(&dir).unwrap());
        assert_eq!(
            std::fs::read_to_string(dir.join("hyprland.lua")).unwrap(),
            OMARCHY_LUA
        );
        assert!(!dir.join("htlx.lua").exists());
        assert!(!dir.join("htlx.conf").exists());
        assert!(
            dir.join("bindings.lua").exists(),
            "the user's own file is left alone"
        );
        assert!(!remove_in(&dir).unwrap());

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn lua_install_without_hyprland_lua_only_writes_the_module() {
        let dir = temp_dir("bare");
        let cfg = Config::with_defaults();
        let report = install_lua_in(&dir, &cfg, "htlx", None, None).unwrap();
        assert!(!report.added_source);
        assert!(report.backup.is_none());
        assert!(dir.join("htlx.lua").exists());
        assert!(!dir.join("hyprland.lua").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_example_matches_the_generated_defaults() {
        let example = include_str!("../../../data/hypr/htlx.lua.example");
        let generated = generate_lua(&Config::with_defaults(), "htlx", &[]);
        let binds = |text: &str| -> Vec<String> {
            text.lines()
                .filter(|l| l.starts_with("hl.bind("))
                .map(str::to_string)
                .collect()
        };
        assert!(example.starts_with(LUA_HEADER));
        assert_eq!(
            binds(example),
            binds(&generated),
            "regenerate data/hypr/htlx.lua.example"
        );
    }
}
