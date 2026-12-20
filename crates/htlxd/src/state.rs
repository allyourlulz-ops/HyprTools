//! State the whole daemon shares.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use htlx_core::config::Config;
use htlx_hypr::Hypr;

pub struct PinnedWindow {
    pub address: String,
    pub class: String,
    pub title: String,
}

pub struct AwakeState {
    /// `None` when not awake by hand.
    pub mode: Option<String>,
    pub pid: Option<u32>,
    /// When a timed session ends.
    pub until: Option<Instant>,
    /// The inhibitor child held while a schedule is active.
    pub schedule_pid: Option<u32>,
    /// Names of the schedules active right now.
    pub schedules: Vec<String>,
    /// We paused hypridle and must resume it when we stop.
    pub paused_hypridle: bool,
}

impl AwakeState {
    pub fn off() -> Self {
        Self {
            mode: None,
            pid: None,
            until: None,
            schedule_pid: None,
            schedules: Vec::new(),
            paused_hypridle: false,
        }
    }
}

pub struct Shared {
    pub config: RwLock<Config>,
    pub hypr: Option<Hypr>,
    pub pinned: Mutex<Vec<PinnedWindow>>,
    pub awake: Mutex<AwakeState>,
    pub highlighter: AtomicBool,
    /// Modifier keys currently held, as a bitmask of `snap::MOD_*`.
    pub modifiers: AtomicU8,
    pub shutdown: AtomicBool,
    pub started: Instant,
}

impl Shared {
    pub fn new(config: Config, hypr: Option<Hypr>) -> Self {
        let highlighter = config
            .module("mouse-utilities")
            .bool_or("highlighter", false);
        Self {
            config: RwLock::new(config),
            hypr,
            pinned: Mutex::new(Vec::new()),
            awake: Mutex::new(AwakeState::off()),
            highlighter: AtomicBool::new(highlighter),
            modifiers: AtomicU8::new(0),
            shutdown: AtomicBool::new(false),
            started: Instant::now(),
        }
    }

    /// Forget any modifier key, for when a device is reopened and a key that was
    /// down can no longer be tracked.
    pub fn release_modifiers(&self) {
        self.modifiers.store(0, Ordering::SeqCst);
    }

    pub fn config(&self) -> Config {
        self.config
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn module_enabled(&self, id: &str) -> bool {
        self.config
            .read()
            .map(|guard| guard.enabled(id))
            .unwrap_or(false)
    }

    pub fn reload_config(&self) -> anyhow::Result<Config> {
        let fresh = Config::load_from(&htlx_core::paths::config_file())?;
        if let Ok(mut guard) = self.config.write() {
            *guard = fresh.clone();
        }
        Ok(fresh)
    }

    pub fn stopping(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    pub fn is_pinned(&self, address: &str) -> bool {
        self.pinned
            .lock()
            .map(|pinned| {
                pinned
                    .iter()
                    .any(|window| htlx_hypr::client::addresses_equal(&window.address, address))
            })
            .unwrap_or(false)
    }
}
