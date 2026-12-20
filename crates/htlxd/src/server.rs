//! The daemon's command server.

use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use htlx_core::paths;
use htlx_core::protocol::{Request, Response};
use htlx_core::util;

use crate::state::Shared;
use crate::{aot, awake};

pub fn bind() -> Result<UnixListener> {
    let path = paths::socket_path();
    if path.exists() {
        // A stale socket from a killed daemon would block a fresh bind.
        match UnixStream::connect(&path) {
            Ok(_) => bail!(
                "another htlxd is already listening at {}",
                path.display()
            ),
            Err(_) => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let listener = UnixListener::bind(&path)
        .with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("securing {}", path.display()))?;
    Ok(listener)
}

/// Accept connections until the daemon is asked to stop.
pub fn serve(shared: Arc<Shared>) -> Result<()> {
    let listener = bind()?;
    listener
        .set_nonblocking(true)
        .context("making the listener non-blocking")?;

    while !shared.stopping() {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    if let Err(err) = handle_connection(shared, stream) {
                        eprintln!("htlxd: client error: {err}");
                    }
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            Err(err) => return Err(err).context("accepting a client"),
        }
    }

    let _ = std::fs::remove_file(paths::socket_path());
    Ok(())
}

fn handle_connection(shared: Arc<Shared>, mut stream: UnixStream) -> Result<()> {
    let reader_stream = stream.try_clone().context("duplicating the client socket")?;
    let mut reader = BufReader::new(reader_stream);
    loop {
        let line = match util::read_line_limited(&mut reader, util::MAX_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(err) => {
                // Reply before closing so the client sees why its request failed.
                let response = Response::err(None, format!("malformed request: {err}"));
                stream
                    .write_all(response.to_line()?.as_bytes())
                    .context("writing a reply")?;
                stream.flush().context("flushing a reply")?;
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => {
                let id = request.id;
                match dispatch(&shared, request) {
                    Ok(data) => Response::ok(id, data),
                    Err(err) => Response::err(id, format!("{err:#}")),
                }
            }
            Err(err) => Response::err(None, format!("malformed request: {err}")),
        };
        stream
            .write_all(response.to_line()?.as_bytes())
            .context("writing a reply")?;
        stream.flush().context("flushing a reply")?;
    }
    Ok(())
}

fn dispatch(shared: &Arc<Shared>, request: Request) -> Result<Value> {
    let args = &request.args;
    match request.cmd.as_str() {
        "ping" => Ok(json!({
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
        })),
        "status" => Ok(status(shared)),
        "reload" => {
            let config = shared.reload_config()?;
            Ok(json!({
                "message": "configuration reloaded",
                "enabled": config.keybinds().len(),
            }))
        }
        "shutdown" => {
            shared.stop();
            Ok(json!({"message": "stopping"}))
        }
        "module.set" => {
            let id = require_str(args, "id")?;
            let enabled = args
                .get("enabled")
                .and_then(|value| value.as_bool())
                .context("module.set needs a boolean `enabled`")?;
            let mut config = shared.config();
            config.set_enabled(&id, enabled);
            config.save()?;
            if let Ok(mut guard) = shared.config.write() {
                *guard = config.clone();
            }
            // Enabling or disabling a module changes the keybinds it contributes.
            let _ = htlx_hypr::binds::install(&config);
            Ok(json!({"message": format!("{id} {}", if enabled { "enabled" } else { "disabled" })}))
        }
        "module.shortcut" => {
            let id = require_str(args, "id")?;
            let shortcut = require_str(args, "shortcut")?;
            if !shortcut.trim().is_empty()
                && htlx_hypr::binds::parse_shortcut(&shortcut).is_none()
            {
                bail!("`{shortcut}` is not a shortcut: expected `MODS, KEY`");
            }
            let mut config = shared.config();
            config.set_shortcut(&id, &shortcut);
            config.save()?;
            if let Ok(mut guard) = shared.config.write() {
                *guard = config.clone();
            }
            let report = htlx_hypr::binds::install(&config)?;
            Ok(json!({
                "message": format!("{id} bound to {shortcut}"),
                "binds": report.binds,
            }))
        }
        "aot.toggle" => aot::toggle(shared),
        "aot.on" => aot::on(shared),
        "aot.off" => aot::off(shared),
        "aot.list" => aot::list(shared),
        "awake.on" => {
            let mode = require_str(args, "mode")?;
            let minutes = args
                .get("minutes")
                .and_then(|value| value.as_u64())
                .map(|value| value as u32);
            awake::on(shared, &mode, minutes)
        }
        "awake.off" => awake::off(shared),
        "awake.toggle" => awake::toggle(shared),
        "awake.status" => Ok(awake::status(shared)),
        "mouse.highlighter" => {
            use std::sync::atomic::Ordering;
            let enabled = !shared.highlighter.load(Ordering::SeqCst);
            shared.highlighter.store(enabled, Ordering::SeqCst);
            let mut config = shared.config();
            config.set_option(
                "mouse-utilities",
                "highlighter",
                toml::Value::Boolean(enabled),
            );
            let _ = config.save();
            Ok(json!({"enabled": enabled}))
        }
        other => bail!("unknown command `{other}`"),
    }
}

fn require_str(args: &Value, key: &str) -> Result<String> {
    args.get(key)
        .and_then(|value| value.as_str())
        .map(|value| value.to_string())
        .with_context(|| format!("missing string argument `{key}`"))
}

fn status(shared: &Arc<Shared>) -> Value {
    let config = shared.config();
    let pinned = shared.pinned.lock().map(|pinned| pinned.len()).unwrap_or(0);
    let enabled: Vec<&str> = htlx_core::MODULES
        .iter()
        .filter(|module| config.enabled(module.id))
        .map(|module| module.id)
        .collect();

    let mut value = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_seconds": shared.started.elapsed().as_secs(),
        "hyprland": shared.hypr.is_some(),
        "pinned_count": pinned,
        "enabled_modules": enabled,
        "highlighter": shared.highlighter.load(std::sync::atomic::Ordering::SeqCst),
    });
    if let Ok(pinned) = shared.pinned.lock() {
        value["pinned"] = json!(pinned
            .iter()
            .map(|window| json!({
                "address": window.address,
                "class": window.class,
                "title": window.title,
            }))
            .collect::<Vec<_>>());
    }
    value["awake"] = awake::status(shared);
    value
}
