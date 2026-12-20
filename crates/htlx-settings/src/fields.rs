//! The dashboard's per-module option schema.
//!
//! One table drives the whole settings UI: if an option is here, the dashboard
//! renders a control for it and persists it; if it is not here, it is still
//! honoured from `config.toml` (unknown keys are preserved), it just has no
//! widget. `docs/MODULES.md` documents the same keys.

use htlx_core::config::ModuleConfig;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Bool { default: bool },
    Int { default: i64, min: i64, max: i64 },
    Float { default: f64, min: f64, max: f64 },
    Text { default: &'static str },
    Choice { options: &'static [&'static str], default: &'static str },
    /// Managed elsewhere (a table or list); shown read-only in the dashboard.
    List { default: &'static str },
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

const fn field(key: &'static str, label: &'static str, help: &'static str, kind: Kind) -> Field {
    Field {
        key,
        label,
        help,
        kind,
    }
}

const AWAKE_MODES: &[&str] = &["indefinite", "timed", "lid"];
const ZONE_LAYOUTS: &[&str] = &[
    "columns-2",
    "columns-3",
    "rows-2",
    "rows-3",
    "grid-2x2",
    "grid-3x2",
    "priority-left",
    "focus-centre",
];
const KEYBOARD_BACKENDS: &[&str] = &["keyd", "hyprland"];
const SNAP_MODIFIERS: &[&str] = &["SUPER", "ALT", "CTRL", "SHIFT"];
const EDGE_SIDES: &[&str] = &["right", "left", "top", "bottom"];

static ALWAYS_ON_TOP: &[Field] = &[field(
    "raise_interval_ms",
    "Re-raise interval",
    "How often a pinned window is pushed back above the stack, in milliseconds.",
    Kind::Int {
        default: 250,
        min: 50,
        max: 5000,
    },
)];

static AWAKE: &[Field] = &[
    field(
        "default_mode",
        "Default mode",
        "What the shortcut asks for: stay up until turned off, for a set time, or also ignore the lid.",
        Kind::Choice {
            options: AWAKE_MODES,
            default: "indefinite",
        },
    ),
    field(
        "default_minutes",
        "Default minutes",
        "Used when the mode is timed.",
        Kind::Int {
            default: 30,
            min: 1,
            max: 1440,
        },
    ),
    field(
        "pause_hypridle",
        "Pause hypridle",
        "Send hypridle the signals that pause and resume its idle timers while Awake is on.",
        Kind::Bool { default: true },
    ),
    field(
        "schedules",
        "Schedules",
        "Named time-of-day windows that keep the machine awake, edited in config.toml.",
        Kind::List {
            default: "schedules = [{ name = \"Work\", days = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"], start = \"09:00\", end = \"17:00\" }]",
        },
    ),
];

static COLOR_PICKER: &[Field] = &[
    field(
        "magnifier",
        "Magnifier",
        "Show the zoomed pixel grid next to the colour panel.",
        Kind::Bool { default: true },
    ),
    field(
        "magnifier_zoom",
        "Magnifier zoom",
        "Pixels per captured pixel in the magnifier.",
        Kind::Int {
            default: 12,
            min: 4,
            max: 32,
        },
    ),
];

static FANCY_ZONES: &[Field] = &[
    field(
        "layout",
        "Layout",
        "Which zone layout the shortcuts and the picker use.",
        Kind::Choice {
            options: ZONE_LAYOUTS,
            default: "columns-2",
        },
    ),
    field(
        "gap",
        "Gap",
        "Pixels left between windows that share an edge.",
        Kind::Int {
            default: 8,
            min: 0,
            max: 64,
        },
    ),
    field(
        "snap_on_drag",
        "Snap on drag",
        "Hold the modifier while dragging a window, then let go over a zone to drop it there. \
         Needs the daemon and access to input devices.",
        Kind::Bool { default: false },
    ),
    field(
        "snap_modifier",
        "Snap modifier",
        "The modifier that has to be held for a drag to snap.",
        Kind::Choice {
            options: SNAP_MODIFIERS,
            default: "SUPER",
        },
    ),
    field(
        "rules",
        "Window rules",
        "Class or title matches that put a new window in a zone as it opens, edited in config.toml.",
        Kind::List {
            default: "rules = [{ class = \"firefox\", zone = 2 }]",
        },
    ),
];

static PREVIEW_PANE: &[Field] = &[field(
    "dpi",
    "PDF resolution",
    "Rasterisation DPI for PDF pages. Higher is sharper and slower.",
    Kind::Int {
        default: 110,
        min: 60,
        max: 300,
    },
)];

static HYPR_RENAME: &[Field] = &[field(
    "presets",
    "Presets",
    "Named search-and-replace rules, edited in config.toml. Run one with \
     `htlx hypr-rename --preset NAME <files…>`.",
    Kind::List {
        default: "presets = [{ name = \"screenshots\", search = \"Screenshot\", replace = \"shot\" }]",
    },
)];

static IMAGE_RESIZER: &[Field] = &[
    field(
        "suffix",
        "Name suffix",
        "Added before the extension when the original is kept.",
        Kind::Text {
            default: "_resized",
        },
    ),
    field(
        "quality",
        "JPEG quality",
        "1 to 100. Only used when writing JPEG.",
        Kind::Int {
            default: 90,
            min: 1,
            max: 100,
        },
    ),
];

static KEYBOARD_MANAGER: &[Field] = &[
    field(
        "backend",
        "Backend",
        "keyd remaps at the kernel interface (needs root once); hyprland routes remaps through wtype.",
        Kind::Choice {
            options: KEYBOARD_BACKENDS,
            default: "keyd",
        },
    ),
    field(
        "remap",
        "Remaps",
        "A list of from/to pairs, edited in config.toml. Run `htlx keyboard-manager list` to see them.",
        Kind::List {
            default: "remap = [{ from = \"capslock\", to = \"esc\" }]",
        },
    ),
];

static MOUSE_UTILITIES: &[Field] = &[
    field(
        "spotlight_radius",
        "Spotlight radius",
        "Size of the ring Find My Mouse draws around the pointer.",
        Kind::Int {
            default: 120,
            min: 40,
            max: 600,
        },
    ),
    field(
        "hide_after_seconds",
        "Hide cursor after",
        "Seconds of inactivity before Hyprland hides the pointer. 0 disables it.",
        Kind::Int {
            default: 3,
            min: 0,
            max: 60,
        },
    ),
    field(
        "highlighter",
        "Click highlighter",
        "Paint a ripple on every mouse click. Needs the daemon and access to input devices.",
        Kind::Bool { default: false },
    ),
];

static CLIPBOARD_HISTORY: &[Field] = &[field(
    "limit",
    "Entries kept",
    "How many unpinned entries the history keeps; pinned ones stay beyond this.",
    Kind::Int {
        default: 50,
        min: 1,
        max: 500,
    },
)];

static MOUSE_WITHOUT_BORDERS: &[Field] = &[
    field(
        "port",
        "Port",
        "TCP port the host listens on.",
        Kind::Int {
            default: 24_800,
            min: 1024,
            max: 65_535,
        },
    ),
    field(
        "edge",
        "Edge",
        "Hand input over when the pointer reaches this edge. The other machine hands back at the opposite one.",
        Kind::Choice {
            options: EDGE_SIDES,
            default: "right",
        },
    ),
    field(
        "share_clipboard",
        "Share clipboard",
        "Put copied text on the other machine's clipboard while the link is up.",
        Kind::Bool { default: true },
    ),
];

static RUN: &[Field] = &[field(
    "max_results",
    "Maximum results",
    "How many results the launcher shows.",
    Kind::Int {
        default: 20,
        min: 5,
        max: 60,
    },
)];

static SCREEN_RULER: &[Field] = &[
    field(
        "snap_radius",
        "Snap radius",
        "How many pixels away an edge can be and still attract the ruler.",
        Kind::Int {
            default: 8,
            min: 0,
            max: 40,
        },
    ),
    field(
        "snap_threshold",
        "Snap sensitivity",
        "Minimum luminance jump that counts as an edge.",
        Kind::Int {
            default: 24,
            min: 4,
            max: 128,
        },
    ),
];

static TEXT_EXTRACTOR: &[Field] = &[field(
    "language",
    "OCR language",
    "Tesseract language pack, for example eng, deu or eng+deu.",
    Kind::Text { default: "eng" },
)];

static VIDEO_CONFERENCE_MUTE: &[Field] = &[
    field(
        "camera_block_command",
        "Camera block command",
        "Shell command that disables the camera. Run with pkexec by default.",
        Kind::Text {
            default: "pkexec modprobe -r uvcvideo",
        },
    ),
    field(
        "camera_unblock_command",
        "Camera unblock command",
        "Shell command that re-enables the camera.",
        Kind::Text {
            default: "pkexec modprobe uvcvideo",
        },
    ),
];

static ZOOMIT: &[Field] = &[
    field(
        "zoom_start",
        "Zoom on open",
        "Magnification when the zoom overlay opens.",
        Kind::Float {
            default: 2.0,
            min: 1.0,
            max: 8.0,
        },
    ),
    field(
        "zoom_step",
        "Zoom step",
        "How much one scroll notch changes the magnification.",
        Kind::Float {
            default: 0.5,
            min: 0.1,
            max: 2.0,
        },
    ),
];

static NONE: &[Field] = &[];

pub fn for_module(id: &str) -> &'static [Field] {
    match id {
        "always-on-top" => ALWAYS_ON_TOP,
        "awake" => AWAKE,
        "clipboard-history" => CLIPBOARD_HISTORY,
        "color-picker" => COLOR_PICKER,
        "fancy-zones" => FANCY_ZONES,
        "preview-pane" => PREVIEW_PANE,
        "image-resizer" => IMAGE_RESIZER,
        "keyboard-manager" => KEYBOARD_MANAGER,
        "mouse-utilities" => MOUSE_UTILITIES,
        "mouse-without-borders" => MOUSE_WITHOUT_BORDERS,
        "hypr-rename" => HYPR_RENAME,
        "run" => RUN,
        "screen-ruler" => SCREEN_RULER,
        "text-extractor" => TEXT_EXTRACTOR,
        "video-conference-mute" => VIDEO_CONFERENCE_MUTE,
        "zoomit" => ZOOMIT,
        _ => NONE,
    }
}

/// The current value of a field, as text, for display.
pub fn current(module: &ModuleConfig, field: &Field) -> String {
    match field.kind {
        Kind::Bool { default } => (if module.bool_or(field.key, default) {
            "true"
        } else {
            "false"
        })
        .to_string(),
        Kind::Int { default, .. } => module.i64_or(field.key, default).to_string(),
        Kind::Float { default, .. } => {
            let value = module.f64_or(field.key, default);
            format!("{value:.2}")
        }
        Kind::Text { default } => module.str_or(field.key, default),
        Kind::Choice { default, .. } => module.str_or(field.key, default),
        Kind::List { .. } => {
            let names = list_names(module, field.key);
            if names.is_empty() {
                "(edited in config.toml)".to_string()
            } else {
                names.join(", ")
            }
        }
    }
}

/// The names of the entries in a list option that have one, for display in
/// the dashboard. A list whose entries are not named (a remap, say) shows none.
fn list_names(module: &ModuleConfig, key: &str) -> Vec<String> {
    module
        .options
        .get(key)
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("name").and_then(|name| name.as_str()))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Turn a field's controls back into a TOML value.
pub fn to_value(field: &Field, text: &str) -> toml::Value {
    match field.kind {
        Kind::Bool { .. } => toml::Value::Boolean(matches!(text, "true" | "1" | "on")),
        Kind::Int { default, .. } => toml::Value::Integer(text.trim().parse().unwrap_or(default)),
        Kind::Float { default, .. } => toml::Value::Float(
            text.trim()
                .parse()
                .unwrap_or(default),
        ),
        Kind::Choice { .. } | Kind::Text { .. } | Kind::List { .. } => {
            toml::Value::String(text.trim().to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use htlx_core::MODULES;

    #[test]
    fn every_documented_module_has_a_schema_or_is_deliberately_empty() {
        // Modules with no options must return an empty slice, not panic.
        for module in MODULES {
            let fields = for_module(module.id);
            for field in fields {
                assert!(!field.key.is_empty());
                assert!(!field.label.is_empty());
            }
        }
        assert!(for_module("file-locksmith").is_empty());
        assert!(!for_module("awake").is_empty());
        assert!(for_module("nonsense").is_empty());
    }

    #[test]
    fn defaults_come_from_the_schema_not_from_a_missing_file() {
        let module = ModuleConfig::default();
        let fields = for_module("awake");
        assert_eq!(current(&module, &fields[0]), "indefinite");
        assert_eq!(current(&module, &fields[1]), "30");
    }

    #[test]
    fn stored_values_win_over_defaults() {
        let mut module = ModuleConfig::default();
        module.set("gap", toml::Value::Integer(16));
        let fields = for_module("fancy-zones");
        let gap = fields.iter().find(|field| field.key == "gap").unwrap();
        assert_eq!(current(&module, gap), "16");
    }

    #[test]
    fn named_list_options_show_their_names() {
        let options: toml::Table = toml::from_str(
            r#"
            presets = [
                { name = "screenshots", search = "Screenshot" },
                { name = "dates", search = "IMG" },
                { search = "no name" },
            ]
            "#,
        )
        .unwrap();
        let module = ModuleConfig {
            options,
            ..ModuleConfig::default()
        };
        let fields = for_module("hypr-rename");
        let presets = fields.iter().find(|field| field.key == "presets").unwrap();
        assert_eq!(current(&module, presets), "screenshots, dates");
    }

    #[test]
    fn a_list_option_without_names_says_edited_in_config() {
        let options: toml::Table =
            toml::from_str(r#"remap = [{ from = "capslock", to = "esc" }]"#).unwrap();
        let module = ModuleConfig {
            options,
            ..ModuleConfig::default()
        };
        let fields = for_module("keyboard-manager");
        let remap = fields.iter().find(|field| field.key == "remap").unwrap();
        assert_eq!(current(&module, remap), "(edited in config.toml)");

        let presets = for_module("hypr-rename");
        let presets = presets.iter().find(|field| field.key == "presets").unwrap();
        assert_eq!(
            current(&ModuleConfig::default(), presets),
            "(edited in config.toml)"
        );
    }

    #[test]
    fn values_round_trip_through_toml() {
        let bool_field = Field {
            key: "b",
            label: "b",
            help: "",
            kind: Kind::Bool { default: false },
        };
        assert_eq!(to_value(&bool_field, "true"), toml::Value::Boolean(true));

        let int_field = Field {
            key: "i",
            label: "i",
            help: "",
            kind: Kind::Int {
                default: 7,
                min: 0,
                max: 10,
            },
        };
        assert_eq!(to_value(&int_field, "9"), toml::Value::Integer(9));
        assert_eq!(to_value(&int_field, "not a number"), toml::Value::Integer(7));

        let float_field = Field {
            key: "f",
            label: "f",
            help: "",
            kind: Kind::Float {
                default: 1.5,
                min: 0.0,
                max: 4.0,
            },
        };
        assert_eq!(to_value(&float_field, "2.5"), toml::Value::Float(2.5));
    }

    #[test]
    fn choice_options_include_the_default() {
        for field in for_module("fancy-zones") {
            if let Kind::Choice { options, default } = field.kind {
                assert!(options.contains(&default), "{} default missing", field.key);
            }
        }
        for field in for_module("keyboard-manager") {
            if let Kind::Choice { options, default } = field.kind {
                assert!(options.contains(&default));
            }
        }
    }
}
