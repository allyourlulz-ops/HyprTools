//! HTLX background daemon.
//!
//! Owns the state a one-shot command cannot: which windows are pinned above
//! everything, the logind inhibitor that keeps the machine awake, the Hyprland
//! event stream, and the optional input watchers.
//!
//! Everything it does is also reachable without it — `htlx always-on-top`,
//! `htlx awake`, `htlx mouse-utilities` all fall back to direct calls — so a
//! session without the daemon loses convenience, not features.

mod aot;
mod awake;
mod rules;
mod server;
mod snap;
mod state;
mod watch;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use anyhow::{bail, Result};
use serde_json::Value;

use htlx_core::ipc;
use htlx_core::paths;
use htlx_hypr::Hypr;

use crate::state::Shared;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("run");

    let result = match command {
        "run" | "start" => run(),
        "status" => status(),
        "stop" => stop(),
        "reload" => reload(),
        other => {
            eprintln!("htlxd: unknown command `{other}`");
            eprintln!("usage: htlxd [run|status|stop|reload]");
            return std::process::ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("htlxd: {err:#}");
            std::process::ExitCode::from(1)
        }
    }
}

fn pid_file() -> std::path::PathBuf {
    paths::runtime_dir().join("daemon.pid")
}

fn run() -> Result<()> {
    if ipc::is_running() {
        println!("htlxd is already running.");
        return Ok(());
    }

    paths::ensure_private_dir(&paths::runtime_dir())?;
    let config = htlx_core::Config::load();
    let hypr = match Hypr::connect() {
        Ok(hypr) => Some(hypr),
        Err(err) => {
            eprintln!("htlxd: no Hyprland connection: {err}");
            eprintln!("htlxd: window features will be unavailable this session");
            None
        }
    };

    let shared = Arc::new(Shared::new(config, hypr));
    std::fs::write(pid_file(), std::process::id().to_string())?;

    install_signal_handlers();

    // Keybinds, once at startup, so a rebuilt binary agrees with its shortcuts.
    let config_now = shared.config();
    if let Err(err) = htlx_hypr::binds::install(&config_now) {
        eprintln!("htlxd: keybinds not installed: {err}");
    }

    let mut handles = Vec::new();
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || watch::events_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || watch::config_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || aot::raise_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || awake::monitor_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || watch::mouse_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || watch::accent_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || snap::modifier_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || snap::drag_loop(shared)));
    }
    {
        let shared = shared.clone();
        handles.push(std::thread::spawn(move || signals_loop(shared)));
    }

    eprintln!(
        "htlxd: ready ({} module(s) enabled, Hyprland {})",
        config_now
            .keybinds()
            .len(),
        if shared.hypr.is_some() { "connected" } else { "unavailable" }
    );

    // Serve until asked to stop. A signal sets the flag the loop watches.
    let serve_result = server::serve(shared.clone());

    shared.stop();
    awake::shutdown(&shared);
    for handle in handles {
        let _ = handle.join();
    }
    let _ = std::fs::remove_file(pid_file());
    let _ = std::fs::remove_file(paths::socket_path());
    eprintln!("htlxd: stopped");
    serve_result
}

static STOP_SIGNAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn handle_signal(_signal: libc::c_int) {
    STOP_SIGNAL.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    // SAFETY: the handler only sets an atomic flag, which is async-signal-safe.
    // The handler is cast through a pointer first: rustc warns about casting a
    // function item straight to an integer on newer versions.
    unsafe {
        libc::signal(libc::SIGTERM, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, handle_signal as *const () as libc::sighandler_t);
    }
}

/// Turn a signal into an orderly shutdown, so the inhibitor is released and the
/// socket is removed.
fn signals_loop(shared: Arc<Shared>) {
    while !shared.stopping() {
        if STOP_SIGNAL.load(Ordering::SeqCst) {
            eprintln!("htlxd: shutting down");
            shared.stop();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn status() -> Result<()> {
    if !ipc::is_running() {
        println!("htlxd is not running.");
        return Ok(());
    }
    let mut client = ipc::Client::connect()?;
    let status: Value = client.call("status", Value::Null)?;
    println!("htlxd {}", status["version"].as_str().unwrap_or("?"));
    println!(
        "  uptime {}s · Hyprland {} · {} window(s) pinned",
        status["uptime_seconds"].as_u64().unwrap_or(0),
        if status["hyprland"].as_bool().unwrap_or(false) {
            "connected"
        } else {
            "unavailable"
        },
        status["pinned_count"].as_u64().unwrap_or(0)
    );
    let awake = &status["awake"];
    println!(
        "  awake: {} ({})",
        if awake["awake"].as_bool().unwrap_or(false) {
            "on"
        } else {
            "off"
        },
        awake["mode"].as_str().unwrap_or("—")
    );
    if let Some(enabled) = status["enabled_modules"].as_array() {
        println!("  enabled modules: {}", enabled.len());
    }
    Ok(())
}

fn stop() -> Result<()> {
    if !ipc::is_running() {
        println!("htlxd is not running.");
        return Ok(());
    }
    let mut client = ipc::Client::connect()?;
    client.call("shutdown", Value::Null)?;
    println!("Asked htlxd to stop.");
    Ok(())
}

fn reload() -> Result<()> {
    if !ipc::is_running() {
        bail!("htlxd is not running");
    }
    let mut client = ipc::Client::connect()?;
    client.call("reload", Value::Null)?;
    println!("Configuration reloaded.");
    Ok(())
}
