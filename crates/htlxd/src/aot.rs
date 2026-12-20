//! Always On Top, held by the daemon.
//!
//! Pinning is float + `pin` + a periodic `alterzorder top`. The re-raise is the
//! part a one-shot command cannot do: Hyprland re-stacks windows on every focus
//! change, so a pinned window must be pushed back above the stack when the
//! event stream says something else took focus.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use htlx_hypr::Hypr;

use crate::state::{PinnedWindow, Shared};

fn hypr(shared: &Shared) -> Result<&Hypr> {
    shared
        .hypr
        .as_ref()
        .context("this htlxd has no Hyprland connection")
}

pub fn toggle(shared: &Arc<Shared>) -> Result<Value> {
    let hypr = hypr(shared)?;
    let window = hypr
        .active_window()?
        .context("there is no focused window to pin")?;

    if shared.is_pinned(&window.address) {
        unpin(shared, &window.address)?;
        return Ok(json!({
            "message": format!("{} unpinned", window.app()),
            "pinned_count": pinned_count(shared),
        }));
    }

    pin(shared, &window.address)?;
    Ok(json!({
        "message": format!("{} pinned above other windows", window.app()),
        "pinned_count": pinned_count(shared),
    }))
}

pub fn on(shared: &Arc<Shared>) -> Result<Value> {
    let hypr = hypr(shared)?;
    let window = hypr
        .active_window()?
        .context("there is no focused window to pin")?;
    if shared.is_pinned(&window.address) {
        return Ok(json!({
            "message": format!("{} is already pinned", window.app()),
            "pinned_count": pinned_count(shared),
        }));
    }
    pin(shared, &window.address)?;
    Ok(json!({
        "message": format!("{} pinned above other windows", window.app()),
        "pinned_count": pinned_count(shared),
    }))
}

pub fn off(shared: &Arc<Shared>) -> Result<Value> {
    let hypr = hypr(shared)?;
    let targets: Vec<String> = {
        let pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
        pinned.iter().map(|window| window.address.clone()).collect()
    };
    if targets.is_empty() {
        if let Some(window) = hypr.active_window()? {
            let _ = hypr.dispatch(&format!("pin address:{}", window.address));
            return Ok(json!({
                "message": format!("{} unpinned", window.app()),
                "pinned_count": 0,
            }));
        }
        return Ok(json!({"message": "nothing was pinned", "pinned_count": 0}));
    }
    for address in targets {
        unpin(shared, &address)?;
    }
    Ok(json!({"message": "unpinned everything", "pinned_count": 0}))
}

pub fn list(shared: &Arc<Shared>) -> Result<Value> {
    let pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<Value> = pinned
        .iter()
        .map(|window| {
            json!({
                "address": window.address,
                "class": window.class,
                "title": window.title,
            })
        })
        .collect();
    Ok(json!({ "pinned": entries }))
}

fn pinned_count(shared: &Shared) -> usize {
    shared
        .pinned
        .lock()
        .map(|pinned| pinned.len())
        .unwrap_or(0)
}

fn pin(shared: &Arc<Shared>, address: &str) -> Result<()> {
    let hypr = hypr(shared)?;
    let window = hypr.window(address)?;
    if let Some(window) = &window {
        if !window.floating {
            let _ = hypr.dispatch(&format!("setfloating address:{address}"));
        }
    }
    let _ = hypr.dispatch(&format!("pin address:{address}"));
    let _ = hypr.dispatch(&format!("alterzorder top,address:{address}"));

    {
        let mut pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
        if !pinned
            .iter()
            .any(|entry| htlx_hypr::client::addresses_equal(&entry.address, address))
        {
            pinned.push(PinnedWindow {
                address: address.to_string(),
                class: window
                    .as_ref()
                    .map(|window| window.app().to_string())
                    .unwrap_or_default(),
                title: window
                    .as_ref()
                    .map(|window| window.title.clone())
                    .unwrap_or_default(),
            });
        }
    }
    Ok(())
}

fn unpin(shared: &Arc<Shared>, address: &str) -> Result<()> {
    let hypr = hypr(shared)?;
    // `pin` toggles, so the same dispatch clears it.
    let _ = hypr.dispatch(&format!("pin address:{address}"));
    let mut pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
    pinned.retain(|entry| !htlx_hypr::client::addresses_equal(&entry.address, address));
    Ok(())
}

/// Keep pinned windows above everything, and forget windows that closed.
pub fn raise_loop(shared: Arc<Shared>) {
    loop {
        if shared.stopping() {
            return;
        }
        let interval = shared
            .config()
            .module("always-on-top")
            .i64_or("raise_interval_ms", 250)
            .clamp(50, 5000) as u64;

        if shared.module_enabled("always-on-top") {
            let addresses: Vec<String> = {
                let pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
                pinned.iter().map(|window| window.address.clone()).collect()
            };
            if !addresses.is_empty() {
                if let Some(hypr) = &shared.hypr {
                    // Ask for the live window list once, instead of once per pin.
                    if let Ok(windows) = hypr.clients() {
                        let mut gone = Vec::new();
                        for address in &addresses {
                            let alive = windows
                                .iter()
                                .any(|window| htlx_hypr::client::addresses_equal(&window.address, address));
                            if alive {
                                let _ = hypr.dispatch(&format!("alterzorder top,address:{address}"));
                            } else {
                                gone.push(address.clone());
                            }
                        }
                        if !gone.is_empty() {
                            let mut pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
                            pinned.retain(|entry| {
                                !gone.iter().any(|address| {
                                    htlx_hypr::client::addresses_equal(&entry.address, address)
                                })
                            });
                        }
                    }
                }
            }
        }

        std::thread::sleep(Duration::from_millis(interval));
    }
}

/// A window that closed must not stay in the pinned list.
pub fn on_event(shared: &Arc<Shared>, event: &htlx_hypr::Event) {
    if event.name != "closewindow" {
        return;
    }
    let Some(address) = event.address() else {
        return;
    };
    let mut pinned = shared.pinned.lock().unwrap_or_else(|e| e.into_inner());
    pinned.retain(|entry| !htlx_hypr::client::addresses_equal(&entry.address, address));
}
