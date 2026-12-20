//! The HTLX utilities.
//!
//! Each module is a self-contained feature with a `run` function that the
//! `htlx` CLI calls. Modules are independent: one failing to find its tool
//! never affects another, and no module needs the daemon to be running except
//! where it says so.

pub mod accent;
pub mod aot;
pub mod awake;
pub mod capture;
pub mod cliphist;
pub mod clipboard;
pub mod colorpicker;
pub mod doctor;
pub mod fancyzones;
pub mod guide;
pub mod hosts;
pub mod keyboard;
pub mod locksmith;
pub mod mouse;
pub mod mwb;
pub mod ocr;
pub mod overlay;
pub mod paste;
pub mod preview;
pub mod registry;
pub mod renamer;
pub mod resizer;
pub mod ruler;
pub mod run;
pub mod scene;
pub mod vc_mute;
pub mod zoomit;

#[cfg(test)]
mod fuzz_tests;

use anyhow::{anyhow, Result};

use htlx_core::config::{Config, ModuleConfig};
use htlx_core::ipc;
use htlx_hypr::Hypr;

/// Shared context handed to every module.
#[derive(Clone)]
pub struct Ctx {
    pub config: Config,
    hypr: Option<Hypr>,
}

impl Ctx {
    /// Load configuration and try to reach Hyprland. A missing compositor is
    /// not an error here: modules that need it say so when they run, and the
    /// ones that do not keep working.
    pub fn load() -> Self {
        let config = Config::load();
        let hypr = Hypr::connect().ok();
        Self { config, hypr }
    }

    pub fn hypr(&self) -> Result<&Hypr> {
        self.hypr
            .as_ref()
            .ok_or_else(|| anyhow!("Hyprland is not reachable from this session"))
    }

    pub fn has_hyprland(&self) -> bool {
        self.hypr.is_some()
    }

    pub fn module(&self, id: &str) -> ModuleConfig {
        self.config.module(id)
    }

    pub fn enabled(&self, id: &str) -> bool {
        self.config.enabled(id)
    }

    /// A daemon connection, or `None` when `htlxd` is not running.
    pub fn daemon(&self) -> Option<ipc::Client> {
        if !ipc::is_running() {
            return None;
        }
        ipc::Client::connect().ok()
    }

    pub fn notify(&self, message: &str) {
        if let Some(hypr) = &self.hypr {
            if self.config.general.notify {
                hypr.notify_ok(message);
            }
        }
    }

    pub fn notify_error(&self, message: &str) {
        if let Some(hypr) = &self.hypr {
            hypr.notify_error(message);
        }
    }
}

/// A one-line, actionable message for the common "the daemon is not running"
/// case, so a keybinding failure is not silent.
pub fn daemon_hint() -> String {
    "htlxd is not running: start it with `htlx daemon start` \
     (or `htlx daemon enable` to start it with every login)"
        .to_string()
}
