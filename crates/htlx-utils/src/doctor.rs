//! `htlx doctor`: one line per setup check, with the fix for each failure.
//!
//! The checks cover what the enabled utilities need: Hyprland, the daemon,
//! access to input devices, the generated keybind fragment, and the external
//! tools the enabled utilities list in their `needs`.

use std::path::Path;

use htlx_core::config::Config;
use htlx_core::{ipc, module, paths, util};

/// One line of the report: a check and, when it fails, what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    /// `None` when the check passed; otherwise the fix.
    pub fix: Option<String>,
}

impl Check {
    pub fn ok(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            fix: None,
        }
    }

    pub fn failed(name: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            fix: Some(fix.into()),
        }
    }

    pub fn passed(&self) -> bool {
        self.fix.is_none()
    }

    /// The line `htlx doctor` prints.
    pub fn line(&self) -> String {
        match &self.fix {
            None => format!("{}: ok", self.name),
            Some(fix) => format!("{}: {}", self.name, fix),
        }
    }

    /// The object `htlx doctor --json` prints for this check.
    pub fn json(&self) -> serde_json::Value {
        match &self.fix {
            None => serde_json::json!({ "name": self.name, "ok": true }),
            Some(fix) => serde_json::json!({ "name": self.name, "ok": false, "fix": fix }),
        }
    }
}

/// Print every check and return whether they all passed.
pub fn run(config: &Config) -> bool {
    let checks = checks(config);
    for check in &checks {
        println!("{}", check.line());
    }
    checks.iter().all(Check::passed)
}

/// Print the checks as one JSON line and return whether they all passed.
pub fn run_json(config: &Config) -> bool {
    let checks = checks(config);
    match serde_json::to_string(&json(&checks)) {
        Ok(line) => println!("{line}"),
        Err(err) => eprintln!("htlx: could not encode the checks: {err}"),
    }
    checks.iter().all(Check::passed)
}

/// The array `htlx doctor --json` prints.
pub fn json(checks: &[Check]) -> serde_json::Value {
    serde_json::Value::Array(checks.iter().map(Check::json).collect())
}

/// The checks, in the order they are printed.
pub fn checks(config: &Config) -> Vec<Check> {
    let mut checks = vec![
        hypr_check(),
        daemon_check(ipc::is_running()),
        input_group_check(lists_group(&current_groups(), "input")),
        uinput_check(Path::new("/dev/uinput").exists()),
        keybind_check(&keybind_fragment()),
    ];
    checks.extend(tool_checks(config));
    checks
}

fn hypr_check() -> Check {
    match htlx_hypr::Hypr::connect() {
        Ok(_) => Check::ok("Hyprland socket"),
        Err(_) => Check::failed(
            "Hyprland socket",
            "not reachable — start Hyprland and run htlx from inside its session",
        ),
    }
}

fn daemon_check(running: bool) -> Check {
    if running {
        Check::ok("daemon")
    } else {
        Check::failed(
            "daemon",
            "not running — start it with `htlx daemon start` (or `htlx daemon enable` to start it with every login)",
        )
    }
}

fn input_group_check(member: bool) -> Check {
    if member {
        Check::ok("input group")
    } else {
        Check::failed(
            "input group",
            "your user is not in it — run `sudo usermod -aG input $USER` and log in again",
        )
    }
}

fn uinput_check(present: bool) -> Check {
    if present {
        Check::ok("/dev/uinput")
    } else {
        Check::failed(
            "/dev/uinput",
            "missing — run `sudo modprobe uinput` (add uinput to /etc/modules-load.d/ to keep it after a reboot)",
        )
    }
}

/// `htlx.lua` on a Lua config (Hyprland 0.55+), `htlx.conf` otherwise.
fn keybind_fragment() -> std::path::PathBuf {
    let dir = paths::hypr_dir();
    match htlx_hypr::binds::detect_format(&dir, None) {
        htlx_hypr::binds::ConfigFormat::Lua => htlx_hypr::binds::lua_snippet(&dir),
        htlx_hypr::binds::ConfigFormat::Hyprlang => paths::hypr_snippet(),
    }
}

fn keybind_check(snippet: &Path) -> Check {
    if snippet.exists() {
        Check::ok("keybind fragment")
    } else {
        Check::failed(
            "keybind fragment",
            format!("missing at {} — run `htlx binds install`", snippet.display()),
        )
    }
}

/// The groups of the user running `htlx`, as `id -nG` lists them — the same
/// list a fresh login sees after `usermod -aG`.
fn current_groups() -> String {
    util::run("id", &["-nG"]).unwrap_or_default()
}

/// Does a space-separated group list contain `name`?
fn lists_group(groups: &str, name: &str) -> bool {
    groups.split_whitespace().any(|group| group == name)
}

/// For a `needs` entry, the command that proves it is installed and the
/// package that provides it. Most entries are the command itself; a few name
/// the package or a command whose package is called something else.
fn provider(need: &str) -> (&str, &str) {
    match need {
        "wl-clipboard" | "wl-copy" => ("wl-copy", "wl-clipboard"),
        "wl-paste" => ("wl-paste", "wl-clipboard"),
        "pdftoppm" => ("pdftoppm", "poppler"),
        "wpctl" => ("wpctl", "wireplumber"),
        "systemd-inhibit" => ("systemd-inhibit", "systemd"),
        "pkexec" => ("pkexec", "polkit"),
        other => (other, other),
    }
}

/// One check per external tool the enabled utilities need, in registry order.
fn tool_checks(config: &Config) -> Vec<Check> {
    tool_checks_with(config, util::which)
}

fn tool_checks_with<F: Fn(&str) -> bool>(config: &Config, which: F) -> Vec<Check> {
    // (need, command, package, modules), one entry per tool.
    let mut wanted: Vec<(&'static str, &'static str, &'static str, Vec<&'static str>)> = Vec::new();
    for entry in module::MODULES {
        if !config.enabled(entry.id) {
            continue;
        }
        for need in entry.needs {
            let (binary, package) = provider(need);
            match wanted.iter_mut().find(|(_, command, _, _)| *command == binary) {
                Some((_, _, _, modules)) => modules.push(entry.id),
                None => wanted.push((need, binary, package, vec![entry.id])),
            }
        }
    }
    wanted
        .into_iter()
        .map(|(need, binary, package, modules)| {
            if which(binary) {
                Check::ok(need)
            } else {
                Check::failed(
                    need,
                    format!(
                        "not found — install the {} package (needed by {})",
                        package,
                        modules.join(", ")
                    ),
                )
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_enabled(ids: &[&str]) -> Config {
        let mut config = Config::with_defaults();
        for entry in module::MODULES {
            config.set_enabled(entry.id, false);
        }
        for id in ids {
            config.set_enabled(id, true);
        }
        config
    }

    #[test]
    fn a_passing_check_prints_ok() {
        assert_eq!(Check::ok("daemon").line(), "daemon: ok");
        assert!(Check::ok("daemon").passed());
    }

    #[test]
    fn a_failing_check_prints_its_fix() {
        let check = Check::failed("daemon", "not running — start it");
        assert_eq!(check.line(), "daemon: not running — start it");
        assert!(!check.passed());
    }

    #[test]
    fn setup_checks_name_the_fix() {
        let daemon = daemon_check(false);
        assert!(daemon.line().contains("htlx daemon start"), "{daemon:?}");
        assert!(daemon_check(true).passed());

        let group = input_group_check(false);
        assert!(group.line().contains("usermod -aG input"), "{group:?}");
        assert!(input_group_check(true).passed());

        let uinput = uinput_check(false);
        assert!(uinput.line().contains("modprobe uinput"), "{uinput:?}");
        assert!(uinput_check(true).passed());

        let snippet = std::env::temp_dir().join(format!(
            "htlx-doctor-missing-{}/htlx.conf",
            std::process::id()
        ));
        let keybinds = keybind_check(&snippet);
        assert!(keybinds.line().contains("htlx binds install"), "{keybinds:?}");
        assert!(keybinds.line().contains("htlx.conf"), "{keybinds:?}");
    }

    #[test]
    fn group_lists_are_checked_by_name() {
        assert!(lists_group("wheel input video", "input"));
        assert!(!lists_group("wheel video", "input"));
        assert!(!lists_group("input2 wheel", "input"));
    }

    #[test]
    fn only_enabled_modules_have_their_tools_checked() {
        let config = only_enabled(&["color-picker"]);
        let checks = tool_checks_with(&config, |_| true);
        let names: Vec<&str> = checks.iter().map(|check| check.name.as_str()).collect();
        assert_eq!(names, ["grim", "wl-copy"]);
        assert!(checks.iter().all(Check::passed));

        // Enabling Text Extractor brings tesseract in; disabling it leaves it out.
        let config = only_enabled(&["color-picker", "text-extractor"]);
        let names: Vec<String> = tool_checks_with(&config, |_| true)
            .into_iter()
            .map(|check| check.name)
            .collect();
        assert!(names.iter().any(|name| name == "tesseract"), "{names:?}");
    }

    #[test]
    fn a_missing_tool_names_the_package_to_install() {
        let config = only_enabled(&["preview-pane"]);
        let checks = tool_checks_with(&config, |_| false);
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].name, "pdftoppm");
        assert!(
            checks[0].line().contains("poppler"),
            "{}",
            checks[0].line()
        );
        assert!(checks[0].line().contains("preview-pane"));

        // wl-copy and wl-clipboard are the same package: proving it through
        // either binary passes the check.
        let config = only_enabled(&["color-picker", "paste-plain-text"]);
        let checks = tool_checks_with(&config, |bin| bin != "grim");
        let wl: Vec<&Check> = checks
            .iter()
            .filter(|check| check.name.starts_with("wl-"))
            .collect();
        assert_eq!(wl.len(), 1, "{checks:?}");
        assert!(wl[0].passed(), "{:?}", wl[0]);
        assert!(checks[0].line().contains("color-picker"));
    }

    #[test]
    fn one_check_per_tool_lists_every_module_that_needs_it() {
        let config = only_enabled(&["color-picker", "screen-ruler"]);
        let checks = tool_checks_with(&config, |bin| bin != "grim");
        let grim: Vec<&Check> = checks
            .iter()
            .filter(|check| check.name == "grim")
            .collect();
        assert_eq!(grim.len(), 1);
        let line = grim[0].line();
        assert!(line.contains("color-picker"), "{line}");
        assert!(line.contains("screen-ruler"), "{line}");
    }

    #[test]
    fn json_is_one_line_of_name_ok_and_fix() {
        let checks = vec![
            Check::ok("daemon"),
            Check::failed("input group", "run usermod -aG input"),
        ];
        let value = json(&checks);
        let array = value.as_array().expect("an array of checks");
        assert_eq!(array.len(), 2);
        assert_eq!(array[0]["name"], "daemon");
        assert_eq!(array[0]["ok"], true);
        assert!(array[0].get("fix").is_none(), "{}", array[0]);

        assert_eq!(array[1]["name"], "input group");
        assert_eq!(array[1]["ok"], false);
        assert_eq!(array[1]["fix"], "run usermod -aG input");

        let line = serde_json::to_string(&value).unwrap();
        assert!(!line.contains('\n'), "{line}");
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed, value);
    }
}
