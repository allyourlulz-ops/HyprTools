//! Configuration: one TOML file, one table per module.
//!
//! ```toml
//! [general]
//! theme = "auto"
//! overlay_opacity = 0.92
//!
//! [modules.always-on-top]
//! enabled = true
//! shortcut = "SUPER, T"
//!
//! [modules.always-on-top.options]
//! raise_interval_ms = 250
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::module::MODULES;
use crate::paths;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// `auto`, `dark` or `light`. Passed to the dashboard.
    pub theme: String,
    /// Opacity of overlay windows (0.2 – 1.0).
    pub overlay_opacity: f64,
    /// Show a Hyprland notification when a module changes state.
    pub notify: bool,
    /// `error`, `warn`, `info`, `debug`.
    pub log_level: String,
}

impl Default for General {
    fn default() -> Self {
        Self {
            theme: "auto".to_string(),
            overlay_opacity: 0.92,
            notify: true,
            log_level: "warn".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModuleConfig {
    pub enabled: bool,
    /// Hyprland notation: `"SUPER SHIFT, T"`. Empty disables the keybind.
    pub shortcut: String,
    /// Module-specific settings, documented per module in `docs/MODULES.md`.
    pub options: toml::Table,
}

impl Default for ModuleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            shortcut: String::new(),
            options: toml::Table::new(),
        }
    }
}

impl ModuleConfig {
    pub fn str_or(&self, key: &str, fallback: &str) -> String {
        self.options
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(fallback)
            .to_string()
    }

    pub fn i64_or(&self, key: &str, fallback: i64) -> i64 {
        self.options
            .get(key)
            .and_then(|v| v.as_integer())
            .unwrap_or(fallback)
    }

    pub fn f64_or(&self, key: &str, fallback: f64) -> f64 {
        self.options
            .get(key)
            .and_then(|v| v.as_float())
            .unwrap_or(fallback)
    }

    pub fn bool_or(&self, key: &str, fallback: bool) -> bool {
        self.options
            .get(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(fallback)
    }

    pub fn set(&mut self, key: &str, value: toml::Value) {
        self.options.insert(key.to_string(), value);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub modules: BTreeMap<String, ModuleConfig>,
}

impl Config {
    /// Configuration with every module at its registry default.
    pub fn with_defaults() -> Self {
        let mut cfg = Config::default();
        cfg.ensure_defaults();
        cfg
    }

    /// Load the user configuration, never failing.
    ///
    /// A missing file is created from defaults. A file that does not parse is
    /// left exactly as it is on disk — the user gets defaults for this run and
    /// a warning, so a typo cannot silently delete their settings.
    pub fn load() -> Self {
        let path = paths::config_file();
        match Self::load_from(&path) {
            Ok(cfg) => cfg,
            Err(err) => {
                if path.exists() {
                    eprintln!(
                        "htlx: {} could not be read ({err}); using defaults and leaving the file alone",
                        path.display()
                    );
                } else {
                    let cfg = Config::with_defaults();
                    if let Err(err) = cfg.save() {
                        eprintln!("htlx: could not write {}: {err}", path.display());
                    }
                    return cfg;
                }
                Config::with_defaults()
            }
        }
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut cfg: Config = toml::from_str(&text)
            .with_context(|| format!("parsing {} as TOML", path.display()))?;
        cfg.ensure_defaults();
        Ok(cfg)
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serialising configuration")
    }

    pub fn save(&self) -> Result<()> {
        let path = paths::config_file();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = self.to_toml()?;
        // Write-then-rename so a crash cannot leave a half-written config.
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Fill in modules added by a newer version without touching existing ones.
    pub fn ensure_defaults(&mut self) {
        for info in MODULES {
            self.modules
                .entry(info.id.to_string())
                .or_insert_with(|| default_for(info.id));
        }
        if self.general.overlay_opacity <= 0.05 {
            self.general.overlay_opacity = General::default().overlay_opacity;
        }
    }

    /// A module's configuration, or its registry default when absent.
    pub fn module(&self, id: &str) -> ModuleConfig {
        self.modules
            .get(id)
            .cloned()
            .unwrap_or_else(|| default_for(id))
    }

    pub fn enabled(&self, id: &str) -> bool {
        self.modules
            .get(id)
            .map(|m| m.enabled)
            .unwrap_or_else(|| default_for(id).enabled)
    }

    /// The shortcut overrides of the active Keyboard Manager profile, when a
    /// profile is selected and saved.
    fn shortcut_overrides(&self) -> Option<toml::Table> {
        let module = self.modules.get("keyboard-manager")?;
        let active = module.options.get("active_profile")?.as_str()?.trim();
        if active.is_empty() {
            return None;
        }
        module
            .options
            .get("profiles")?
            .as_table()?
            .get(active)?
            .as_table()
            .cloned()
    }

    pub fn shortcut(&self, id: &str) -> String {
        if let Some(overrides) = self.shortcut_overrides() {
            if let Some(shortcut) = overrides.get(id).and_then(|value| value.as_str()) {
                return shortcut.trim().to_string();
            }
        }
        self.modules
            .get(id)
            .map(|m| m.shortcut.clone())
            .unwrap_or_else(|| default_for(id).shortcut)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        self.modules
            .entry(id.to_string())
            .or_insert_with(|| default_for(id))
            .enabled = enabled;
    }

    pub fn set_shortcut(&mut self, id: &str, shortcut: &str) {
        self.modules
            .entry(id.to_string())
            .or_insert_with(|| default_for(id))
            .shortcut = shortcut.trim().to_string();
    }

    pub fn set_option(&mut self, id: &str, key: &str, value: toml::Value) {
        self.modules
            .entry(id.to_string())
            .or_insert_with(|| default_for(id))
            .set(key, value);
    }

    /// Enabled modules that carry a shortcut, in presentation order.
    pub fn keybinds(&self) -> Vec<(&'static crate::module::ModuleInfo, String)> {
        MODULES
            .iter()
            .filter(|m| self.enabled(m.id))
            .map(|m| (m, self.shortcut(m.id)))
            .filter(|(_, s)| !s.trim().is_empty())
            .collect()
    }
}

fn default_for(id: &str) -> ModuleConfig {
    let info = crate::module::find(id);
    ModuleConfig {
        enabled: info.map(|i| i.default_enabled).unwrap_or(false),
        shortcut: info.map(|i| i.default_shortcut).unwrap_or("").to_string(),
        options: toml::Table::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = format!(
            "htlx-test-{}-{}-{}",
            std::process::id(),
            crate::util::timestamp(),
            name
        );
        std::env::temp_dir().join(unique).join("config.toml")
    }

    #[test]
    fn defaults_cover_every_module() {
        let cfg = Config::with_defaults();
        for info in MODULES {
            assert!(cfg.modules.contains_key(info.id), "{} missing", info.id);
        }
        assert_eq!(cfg.shortcut("always-on-top"), "SUPER, T");
        assert!(cfg.enabled("run"));
        assert!(!cfg.enabled("mouse-without-borders"));
    }

    #[test]
    fn round_trips_through_toml() {
        let mut cfg = Config::with_defaults();
        cfg.set_enabled("zoomit", true);
        cfg.set_shortcut("zoomit", "SUPER ALT, Z");
        cfg.set_option("zoomit", "zoom_step", toml::Value::Float(1.5));

        let text = cfg.to_toml().unwrap();
        let back: Config = toml::from_str(&text).unwrap();

        assert_eq!(back.shortcut("zoomit"), "SUPER ALT, Z");
        assert!(back.enabled("zoomit"));
        assert_eq!(back.module("zoomit").f64_or("zoom_step", 1.2), 1.5);
        assert_eq!(back.modules.len(), cfg.modules.len());
    }

    #[test]
    fn missing_file_gets_defaults_and_is_written() {
        let path = temp_path("missing");
        assert!(!path.exists());
        // load_from errors for a missing file; save_to creates it.
        assert!(Config::load_from(&path).is_err());
        Config::with_defaults().save_to(&path).unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.modules.len(), crate::MODULES.len());
    }

    #[test]
    fn broken_file_is_preserved() {
        let path = temp_path("broken");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[modules.run\nenabled = tru").unwrap();
        assert!(Config::load_from(&path).is_err());
        let still = fs::read_to_string(&path).unwrap();
        assert!(still.contains("[modules.run"), "file must not be rewritten");
    }

    #[test]
    fn unknown_keys_survive_a_load_save_cycle() {
        let path = temp_path("unknown");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"
[general]
theme = "dark"
future_option = 7

[modules.color-picker]
enabled = true
shortcut = "SUPER, C"

[modules.color-picker.options]
format = "hsl"
also_future = "kept"
"#,
        )
        .unwrap();

        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.module("color-picker").str_or("format", "hex"), "hsl");
        cfg.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("also_future = \"kept\""), "{text}");
    }

    #[test]
    fn options_have_typed_fallbacks() {
        let module = ModuleConfig::default();
        assert_eq!(module.i64_or("nope", 42), 42);
        assert_eq!(module.str_or("nope", "x"), "x");
        assert!(!module.bool_or("nope", false));
        assert_eq!(module.f64_or("nope", 0.5), 0.5);
    }

    #[test]
    fn keybinds_only_include_enabled_modules_with_shortcuts() {
        let mut cfg = Config::with_defaults();
        cfg.set_enabled("awake", false);
        let binds = cfg.keybinds();
        assert!(binds.iter().all(|(m, s)| m.id != "awake" && !s.is_empty()));
        assert!(binds.iter().any(|(m, _)| m.id == "always-on-top"));
    }

    #[test]
    fn active_profile_overrides_shortcuts_and_empty_unbinds() {
        let mut cfg = Config::with_defaults();
        let base = cfg.shortcut("color-picker");
        let profiles: toml::Table = toml::from_str(
            r#"
            work = { color-picker = "SUPER SHIFT, K", awake = "" }
            present = { color-picker = "SUPER ALT, C" }
            "#,
        )
        .unwrap();
        cfg.set_option("keyboard-manager", "profiles", toml::Value::Table(profiles));

        // No profile selected: shortcuts are what they were.
        assert_eq!(cfg.shortcut("color-picker"), base);

        cfg.set_option(
            "keyboard-manager",
            "active_profile",
            toml::Value::String("work".into()),
        );
        assert_eq!(cfg.shortcut("color-picker"), "SUPER SHIFT, K");
        let binds = cfg.keybinds();
        assert!(
            binds
                .iter()
                .any(|(m, s)| m.id == "color-picker" && s == "SUPER SHIFT, K"),
            "{binds:?}"
        );
        assert!(binds.iter().all(|(m, _)| m.id != "awake"), "{binds:?}");

        cfg.set_option(
            "keyboard-manager",
            "active_profile",
            toml::Value::String("present".into()),
        );
        assert_eq!(cfg.shortcut("color-picker"), "SUPER ALT, C");

        cfg.set_option(
            "keyboard-manager",
            "active_profile",
            toml::Value::String("missing".into()),
        );
        assert_eq!(cfg.shortcut("color-picker"), base);
    }
}
