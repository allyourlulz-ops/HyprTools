//! Awake, held by the daemon.
//!
//! A logind inhibitor lives in a child process, which is the whole trick: the
//! inhibitor is released the moment that child dies, so a crashed or killed
//! daemon cannot leave the machine unable to sleep.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use htlx_core::schedule;
use htlx_core::util;

use crate::state::{AwakeState, Shared};

struct Running {
    child: Child,
    mode: String,
    until: Option<Instant>,
}

fn spawn_inhibitor(mode: &str, minutes: Option<u32>) -> Result<Running> {
    util::require_tool("systemd-inhibit", "systemd")?;

    let what = if mode == "lid" {
        "idle:sleep:handle-lid-switch"
    } else {
        "idle:sleep"
    };
    let duration = match minutes {
        Some(minutes) => (minutes as u64 * 60).to_string(),
        None => "infinity".to_string(),
    };

    let child = Command::new("systemd-inhibit")
        .args([
            "--what",
            what,
            "--who",
            "HTLX Awake",
            "--why",
            "HTLX Awake is keeping this session up",
            "--mode",
            "block",
            "sleep",
            &duration,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("starting systemd-inhibit")?;

    Ok(Running {
        child,
        mode: mode.to_string(),
        until: minutes.map(|minutes| Instant::now() + Duration::from_secs(minutes as u64 * 60)),
    })
}

fn hypridle_pid() -> Option<i32> {
    let output = std::process::Command::new("pgrep")
        .args(["-x", "hypridle"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().next()?.trim().parse().ok()
}

fn signal_hypridle(signal: i32) {
    if let Some(pid) = hypridle_pid() {
        unsafe { libc::kill(pid, signal) };
    }
}

pub fn on(shared: &Arc<Shared>, mode: &str, minutes: Option<u32>) -> Result<Value> {
    if !matches!(mode, "indefinite" | "timed" | "lid") {
        bail!("unknown mode `{mode}`: use indefinite, timed or lid");
    }
    if mode == "timed" && minutes.unwrap_or(0) == 0 {
        bail!("timed mode needs a positive number of minutes");
    }

    let mut state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pid) = state.pid {
        if unsafe { libc::kill(pid as i32, 0) } == 0 {
            return Ok(json!({
                "message": "already awake; turn it off first",
                "mode": state.mode,
            }));
        }
    }

    let running = spawn_inhibitor(mode, minutes)?;
    let pid = running.child.id();

    let mut paused_hypridle = state.paused_hypridle;
    let should_pause = shared
        .config()
        .module("awake")
        .bool_or("pause_hypridle", true);
    if should_pause && !paused_hypridle {
        // Best effort: hypridle pauses on SIGUSR1 and resumes on SIGUSR2.
        signal_hypridle(libc::SIGUSR1);
        paused_hypridle = true;
    }

    state.mode = Some(running.mode.clone());
    state.pid = Some(pid);
    state.until = running.until;
    state.paused_hypridle = paused_hypridle;
    // The child is reaped by the monitor thread; keep it alive by forgetting it
    // here (it must outlive this function).
    let until = running.until;
    let reported_mode = running.mode.clone();
    std::mem::forget(running);

    Ok(json!({
        "message": match reported_mode.as_str() {
            "timed" => format!("awake for {} minutes", minutes.unwrap_or(0)),
            "lid" => "awake, even with the lid closed".to_string(),
            _ => "awake until turned off".to_string(),
        },
        "mode": reported_mode,
        "until": until.map(|instant| {
            format!("{}", instant.duration_since(Instant::now()).as_secs())
        }),
    }))
}

pub fn off(shared: &Arc<Shared>) -> Result<Value> {
    let mut state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
    let Some(pid) = state.pid else {
        return Ok(json!({"message": "already off"}));
    };

    // SIGTERM ends the `sleep` child, which drops the inhibitor.
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    state.mode = None;
    state.pid = None;
    state.until = None;
    if state.schedule_pid.is_none() && state.paused_hypridle {
        signal_hypridle(libc::SIGUSR2);
        state.paused_hypridle = false;
    }
    Ok(json!({"message": "awake turned off"}))
}

pub fn toggle(shared: &Arc<Shared>) -> Result<Value> {
    let awake = {
        let state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
        state.pid.is_some()
    };
    if awake {
        off(shared)
    } else {
        on(shared, "indefinite", None)
    }
}

pub fn status(shared: &Arc<Shared>) -> Value {
    let state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
    let manual = state.pid.is_some();
    let scheduled = !state.schedules.is_empty();
    let mode = if manual {
        state.mode.clone()
    } else if scheduled {
        Some("schedule".to_string())
    } else {
        None
    };
    let message = match (manual, scheduled) {
        (true, true) => format!(
            "Awake is on ({}); schedule {} is active.",
            state.mode.clone().unwrap_or_else(|| "on".to_string()),
            state.schedules.join(", ")
        ),
        (true, false) => "Awake is on.".to_string(),
        (false, true) => format!("Awake is on: schedule {}.", state.schedules.join(", ")),
        (false, false) => "Awake is off.".to_string(),
    };
    let mut value = json!({
        "awake": manual || scheduled,
        "mode": mode,
        "pid": state.pid.or(state.schedule_pid),
        "hypridle_paused": state.paused_hypridle,
        "schedules": state.schedules.clone(),
        "message": message,
    });
    if let Some(until) = state.until {
        let remaining = until.saturating_duration_since(Instant::now()).as_secs();
        value["remaining_seconds"] = json!(remaining);
    }
    value
}

/// Hold the inhibitor while any schedule is active and release it when the
/// last one ends.
fn sync_schedule(shared: &Arc<Shared>, active: &[String]) {
    let mut state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
    if active.is_empty() {
        if let Some(pid) = state.schedule_pid.take() {
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
        state.schedules.clear();
        if state.pid.is_none() && state.paused_hypridle {
            signal_hypridle(libc::SIGUSR2);
            state.paused_hypridle = false;
        }
        return;
    }

    state.schedules = active.to_vec();
    let alive = state
        .schedule_pid
        .map(|pid| unsafe { libc::kill(pid as i32, 0) } == 0)
        .unwrap_or(false);
    if alive {
        return;
    }
    state.schedule_pid = None;
    match spawn_inhibitor("schedule", None) {
        Ok(running) => {
            state.schedule_pid = Some(running.child.id());
            std::mem::forget(running);
            let should_pause = shared
                .config()
                .module("awake")
                .bool_or("pause_hypridle", true);
            if should_pause && !state.paused_hypridle {
                signal_hypridle(libc::SIGUSR1);
                state.paused_hypridle = true;
            }
        }
        Err(err) => eprintln!("awake: schedule inhibitor did not start: {err}"),
    }
}

/// Clear the state when a timed inhibitor ends on its own, resume hypridle
/// once nothing holds it, and hold or release the inhibitor for schedules.
pub fn monitor_loop(shared: Arc<Shared>) {
    let mut cached: Option<toml::Value> = None;
    let mut schedules: Vec<schedule::Schedule> = Vec::new();
    loop {
        if shared.stopping() {
            return;
        }
        let current = shared
            .config()
            .module("awake")
            .options
            .get("schedules")
            .cloned();
        if current != cached {
            cached = current;
            schedules = schedule::schedules(&shared.config());
        }
        let (weekday, minute) = schedule::local_now();
        let active = schedule::active_names(&schedules, weekday, minute);
        sync_schedule(&shared, &active);

        {
            let mut state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pid) = state.pid {
                let alive = unsafe { libc::kill(pid as i32, 0) } == 0;
                let expired = state
                    .until
                    .map(|until| Instant::now() >= until)
                    .unwrap_or(false);
                if !alive || expired {
                    state.mode = None;
                    state.pid = None;
                    state.until = None;
                    if state.schedule_pid.is_none() && state.paused_hypridle {
                        signal_hypridle(libc::SIGUSR2);
                        state.paused_hypridle = false;
                    }
                    drop(state);
                    if let Some(hypr) = &shared.hypr {
                        hypr.notify_ok("Awake turned off");
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(750));
    }
}

/// Stop any inhibitor this daemon started; used on shutdown.
pub fn shutdown(shared: &Shared) {
    let mut state = shared.awake.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pid) = state.pid {
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }
    if let Some(pid) = state.schedule_pid {
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }
    if state.paused_hypridle {
        signal_hypridle(libc::SIGUSR2);
    }
    *state = AwakeState::off();
}
