//! Watchers: Hyprland events, configuration reloads, click highlighting and
//! Quick Accent's long-press listener.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use htlx_hypr::{Event, EventStream};

use crate::state::Shared;
use crate::aot;

/// Follow Hyprland's event socket until it closes, then reconnect.
pub fn events_loop(shared: Arc<Shared>) {
    while !shared.stopping() {
        let Some(hypr) = shared.hypr.clone() else {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        match EventStream::connect(&hypr) {
            Ok(mut stream) => {
                while let Some(event) = stream.next_event() {
                    if shared.stopping() {
                        return;
                    }
                    handle_event(&shared, &event);
                }
                // Hyprland exited or reloaded its event socket.
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(_) => std::thread::sleep(Duration::from_secs(5)),
        }
    }
}

fn handle_event(shared: &Arc<Shared>, event: &Event) {
    aot::on_event(shared, event);
    crate::rules::on_event(shared, event);
}

/// Reload the configuration when the file changes, and refresh the keybind
/// fragment when the shortcut set changes with it.
pub fn config_loop(shared: Arc<Shared>) {
    let path = htlx_core::paths::config_file();
    let mut last: Option<SystemTime> = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok();

    while !shared.stopping() {
        std::thread::sleep(Duration::from_secs(2));
        let modified = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        if modified.is_some() && modified != last {
            last = modified;
            match shared.reload_config() {
                Ok(config) => {
                    // Rewriting the fragment is cheap and makes a dashboard
                    // change take effect without a daemon restart.
                    match htlx_hypr::binds::install(&config) {
                        Ok(report) => {
                            eprintln!(
                                "htlxd: configuration reloaded ({} keybind(s))",
                                report.binds
                            );
                        }
                        Err(err) => eprintln!("htlxd: configuration loaded, but keybinds were not updated: {err}"),
                    }
                }
                Err(err) => eprintln!("htlxd: configuration reload failed, keeping the old one: {err}"),
            }
        }
    }
}

/// Paint a ripple wherever a mouse button is pressed, when the user asked for it.
pub fn mouse_loop(shared: Arc<Shared>) {
    let mut buffer = Vec::new();
    loop {
        if shared.stopping() {
            return;
        }
        if !shared.highlighter.load(Ordering::SeqCst) || !shared.module_enabled("mouse-utilities")
        {
            std::thread::sleep(Duration::from_millis(800));
            buffer.clear();
            continue;
        }

        let devices: Vec<_> = htlx_input::devices()
            .into_iter()
            .filter(|path| htlx_input::evdev::is_keyboard(path))
            .collect();
        if devices.is_empty() {
            // No permission to read input devices: stay quiet, the dashboard
            // already reports that the module needs the `input` group.
            std::thread::sleep(Duration::from_secs(10));
            continue;
        }

        let mut readers: Vec<htlx_input::Reader> = devices
            .iter()
            .filter_map(|path| htlx_input::Reader::open(path).ok())
            .collect();
        if readers.is_empty() {
            std::thread::sleep(Duration::from_secs(10));
            continue;
        }

        while !readers.is_empty() && !shared.stopping() && shared.highlighter.load(Ordering::SeqCst)
        {
            let mut progress = false;
            for reader in readers.iter_mut() {
                let Ok(_) = reader.read(&mut buffer) else {
                    continue;
                };
                progress = true;
                for event in buffer.drain(..) {
                    if event.is_press() && (0x110..=0x117).contains(&event.code) {
                        spawn_ripple(&shared, event.code);
                    }
                }
            }
            if !progress {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        readers.clear();
    }
}

/// Where the `htlx` helper binary is: beside the daemon, or on `PATH`.
pub fn htlx_binary() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .map(|path| path.with_file_name("htlx"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("htlx"))
}

fn spawn_ripple(shared: &Shared, button: u16) {
    let Some(hypr) = &shared.hypr else {
        return;
    };
    let Ok((x, y)) = hypr.cursor_pos() else {
        return;
    };
    let binary = htlx_binary();
    let _ = std::process::Command::new(binary)
        .args([
            "mouse-ripple",
            "--x",
            &x.to_string(),
            "--y",
            &y.to_string(),
            "--button",
            &button.to_string(),
        ])
        .spawn();
}

/// Keep Quick Accent's long-press listener alive while the module is enabled.
pub fn accent_loop(shared: Arc<Shared>) {
    let binary = htlx_binary();

    let mut child: Option<std::process::Child> = None;
    let mut next_start = Instant::now();

    loop {
        if shared.stopping() {
            if let Some(mut child) = child.take() {
                let _ = child.kill();
            }
            return;
        }

        let enabled = shared.module_enabled("quick-accent");
        if enabled {
            let finished = match child.as_mut() {
                Some(child) => match child.try_wait() {
                    Ok(Some(_)) => true,
                    Ok(None) => false,
                    Err(_) => true,
                },
                None => true,
            };
            if finished && Instant::now() >= next_start {
                child = std::process::Command::new(&binary)
                    .args(["quick-accent", "--listen"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .ok();
                // Do not hammer a failing listener.
                next_start = Instant::now() + Duration::from_secs(10);
            }
        } else if let Some(mut running) = child.take() {
            let _ = running.kill();
        }

        std::thread::sleep(Duration::from_secs(2));
    }
}
