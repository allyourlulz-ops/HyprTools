//! The module registry.
//!
//! This table is the single source of truth for what HTLX ships: the dashboard
//! builds itself from it, `htlx --help` prints it, and the keybind generator
//! walks it. Adding a utility means adding one entry here and one `run`
//! function in `htlx-utils`.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Maturity {
    /// Works, is covered by CI, and degrades cleanly.
    Stable,
    /// Works on the happy path; known rough edges documented.
    Beta,
    /// Needs something unusual (extra kernel module, root, a second machine).
    Experimental,
}

impl Maturity {
    pub fn as_str(self) -> &'static str {
        match self {
            Maturity::Stable => "stable",
            Maturity::Beta => "beta",
            Maturity::Experimental => "experimental",
        }
    }
}

impl fmt::Display for Maturity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Static description of one utility.
#[derive(Debug, Clone, Copy)]
pub struct ModuleInfo {
    /// Stable identifier: config key, CLI subcommand, IPC argument.
    pub id: &'static str,
    pub title: &'static str,
    /// One sentence shown under the title in the dashboard.
    pub summary: &'static str,
    /// Icon name from the freedesktop icon theme.
    pub icon: &'static str,
    /// `MODS, KEY` in Hyprland notation; empty means "no global shortcut".
    pub default_shortcut: &'static str,
    /// Argument appended to `htlx` for the module's primary action.
    pub action: &'static str,
    pub maturity: Maturity,
    /// External tools the module drives, with the packages that provide them.
    pub needs: &'static [&'static str],
    /// Enabled in a fresh configuration?
    pub default_enabled: bool,
}

const fn m(
    id: &'static str,
    title: &'static str,
    summary: &'static str,
    icon: &'static str,
    default_shortcut: &'static str,
    action: &'static str,
    maturity: Maturity,
    needs: &'static [&'static str],
    default_enabled: bool,
) -> ModuleInfo {
    ModuleInfo {
        id,
        title,
        summary,
        icon,
        default_shortcut,
        action,
        maturity,
        needs,
        default_enabled,
    }
}

/// All 22 utilities, in the order they are presented.
pub static MODULES: &[ModuleInfo] = &[
    m(
        "always-on-top",
        "Always On Top",
        "Pin the focused window above every other window with one shortcut.",
        "view-pin-symbolic",
        "SUPER, T",
        "always-on-top",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "awake",
        "Awake",
        "Keep the machine (and optionally the lid) from sleeping, without editing power settings.",
        "alarm-symbolic",
        "SUPER SHIFT, A",
        "awake",
        Maturity::Stable,
        &["systemd-inhibit"],
        true,
    ),
    m(
        "color-picker",
        "Color Picker",
        "Pick any pixel on screen and get HEX, RGB, HSL, HSV and CMYK.",
        "color-select-symbolic",
        "SUPER SHIFT, C",
        "color-picker",
        Maturity::Stable,
        &["grim", "wl-copy"],
        true,
    ),
    m(
        "fancy-zones",
        "FancyZones",
        "Window layouts you can snap to, per monitor, with an editor for your own.",
        "view-grid-symbolic",
        "SUPER SHIFT, Z",
        "fancy-zones",
        Maturity::Beta,
        &[],
        true,
    ),
    m(
        "preview-pane",
        "Preview Pane",
        "Preview SVG, Markdown, PDF, images and text without opening a full application.",
        "document-open-symbolic",
        "",
        "preview",
        Maturity::Stable,
        &["pdftoppm"],
        true,
    ),
    m(
        "file-locksmith",
        "File Locksmith",
        "See which processes hold a file open, and end them.",
        "system-lock-screen-symbolic",
        "SUPER SHIFT, L",
        "file-locksmith",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "hosts-editor",
        "Host File Editor",
        "Edit /etc/hosts with parsing, validation and an automatic backup.",
        "network-workgroup-symbolic",
        "",
        "hosts-editor",
        Maturity::Stable,
        &["pkexec"],
        true,
    ),
    m(
        "image-resizer",
        "Image Resizer",
        "Resize and convert images from the file manager or the command line.",
        "image-x-generic-symbolic",
        "",
        "image-resizer",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "keyboard-manager",
        "Keyboard Manager",
        "Remap keys and shortcuts through keyd or Hyprland, from one table.",
        "input-keyboard-symbolic",
        "",
        "keyboard-manager",
        Maturity::Beta,
        &["keyd"],
        false,
    ),
    m(
        "mouse-utilities",
        "Mouse Utilities",
        "Find my mouse, click highlighter, crosshairs and a cursor that hides itself.",
        "input-mouse-symbolic",
        "SUPER SHIFT, M",
        "mouse-utilities",
        Maturity::Beta,
        &[],
        false,
    ),
    m(
        "mouse-without-borders",
        "Mouse Without Borders",
        "Share one keyboard and mouse between two machines over the local network.",
        "network-transmit-receive-symbolic",
        "",
        "mouse-without-borders",
        Maturity::Experimental,
        &[],
        false,
    ),
    m(
        "paste-plain-text",
        "Paste as Plain Text",
        "Paste clipboard text stripped of its formatting.",
        "edit-paste-symbolic",
        "SUPER SHIFT, V",
        "paste-plain-text",
        Maturity::Stable,
        &["wl-clipboard", "wtype"],
        true,
    ),
    m(
        "hypr-rename",
        "HyprRename",
        "Batch rename with search and replace, regular expressions and a preview.",
        "edit-rename-symbolic",
        "",
        "hypr-rename",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "run",
        "HTLX Run",
        "A launcher for applications, files, windows, calculator and shell commands.",
        "system-search-symbolic",
        "ALT, SPACE",
        "run",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "quick-accent",
        "Quick Accent",
        "Type accented characters by holding a letter down.",
        "input-keyboard-virtual-symbolic",
        "",
        "quick-accent",
        Maturity::Experimental,
        &["wtype"],
        false,
    ),
    m(
        "registry-preview",
        "Registry Preview",
        "Preview, compare and apply dconf settings before they touch the desktop.",
        "text-x-generic-symbolic",
        "",
        "registry-preview",
        Maturity::Beta,
        &["dconf"],
        true,
    ),
    m(
        "screen-ruler",
        "Screen Ruler",
        "Measure distances on screen, snapping to detected image edges.",
        "accessories-calculator-symbolic",
        "SUPER SHIFT, R",
        "screen-ruler",
        Maturity::Stable,
        &["grim"],
        true,
    ),
    m(
        "shortcut-guide",
        "Shortcut Guide",
        "A full-screen overlay of the Hyprland shortcuts that work right now.",
        "preferences-desktop-keyboard-symbolic",
        "SUPER, SLASH",
        "shortcut-guide",
        Maturity::Stable,
        &[],
        true,
    ),
    m(
        "text-extractor",
        "Text Extractor",
        "Copy text from anywhere on screen with OCR.",
        "edit-copy-symbolic",
        "SUPER SHIFT, X",
        "text-extractor",
        Maturity::Beta,
        &["grim", "tesseract"],
        true,
    ),
    m(
        "video-conference-mute",
        "Video Conference Mute",
        "Mute the microphone and block the camera in one keystroke.",
        "camera-web-symbolic",
        "SUPER SHIFT, Q",
        "video-conference-mute",
        Maturity::Beta,
        &["wpctl"],
        false,
    ),
    m(
        "zoomit",
        "ZoomIt",
        "Zoom, annotate and record the screen for demos.",
        "zoom-in-symbolic",
        "SUPER SHIFT, D",
        "zoomit",
        Maturity::Beta,
        &["grim", "wf-recorder"],
        false,
    ),
    m(
        "clipboard-history",
        "Clipboard History",
        "Keep the last copied text and images, and paste any of them back.",
        "document-open-recent-symbolic",
        "SUPER, V",
        "clipboard-history",
        Maturity::Beta,
        &["wl-clipboard", "wtype"],
        false,
    ),
];

/// Look a module up by id.
pub fn find(id: &str) -> Option<&'static ModuleInfo> {
    MODULES.iter().find(|m| m.id == id)
}

/// Closest id to `input`, for "did you mean" messages.
pub fn nearest(input: &str) -> Option<&'static str> {
    let mut best: Option<(usize, &'static str)> = None;
    for module in MODULES {
        let d = edit_distance(input, module.id);
        if best.map(|(b, _)| d < b).unwrap_or(true) {
            best = Some((d, module.id));
        }
    }
    best.filter(|(d, _)| *d <= 4).map(|(_, id)| id)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_has_all_twenty_two_modules() {
        assert_eq!(MODULES.len(), 22, "21 from the spec plus clipboard history");
    }

    #[test]
    fn ids_are_unique() {
        let mut seen = HashSet::new();
        for module in MODULES {
            assert!(seen.insert(module.id), "duplicate id {}", module.id);
        }
    }

    #[test]
    fn every_module_is_reachable() {
        for module in MODULES {
            assert!(!module.action.is_empty(), "{} has no action", module.id);
            assert!(find(module.id).is_some());
        }
    }

    #[test]
    fn defaults_are_documented_order() {
        // The dashboard shows modules in this order; a reshuffle is a UX change.
        assert_eq!(MODULES[0].id, "always-on-top");
        assert_eq!(MODULES[20].id, "zoomit");
        assert_eq!(MODULES[21].id, "clipboard-history");
    }

    #[test]
    fn nearest_suggests_typos() {
        assert_eq!(nearest("colr-picker"), Some("color-picker"));
        assert_eq!(nearest("fancyzone"), Some("fancy-zones"));
        assert_eq!(nearest("zzzzzzzzzz"), None);
    }
}
