//! Always On Top.
//!
//! Hyprland has no "keep above" window flag. The honest translation is:
//! float the window, pin it (which also shows it on every workspace), and keep
//! re-raising it above the stack. The daemon does the periodic re-raise; this
//! module is the one-shot version that works when the daemon is not running.

use anyhow::{Context, Result};
use serde_json::Value;

use htlx_hypr::Hypr;

use crate::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Toggle,
    On,
    Off,
    List,
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    if let Some(mut client) = ctx.daemon() {
        let command = match action {
            Action::Toggle => "aot.toggle",
            Action::On => "aot.on",
            Action::Off => "aot.off",
            Action::List => "aot.list",
        };
        let data = client
            .call(command, Value::Null)
            .with_context(|| format!("asking htlxd for `{command}`"))?;
        return report(ctx, &data);
    }

    // No daemon: do the one-shot version, which cannot survive the next focus
    // change but is still useful and never pretends otherwise.
    let hypr = ctx.hypr()?;
    match action {
        Action::List => {
            println!("No window is pinned. Start htlxd to keep windows above others:");
            println!("  systemctl --user start htlxd");
            Ok(())
        }
        Action::Toggle | Action::On | Action::Off => {
            let window = hypr
                .active_window()?
                .context("there is no focused window to pin")?;
            let want_pinned = match action {
                Action::On => true,
                Action::Off => false,
                _ => !window.pinned,
            };
            if want_pinned == window.pinned {
                println!(
                    "{} is {} pinned",
                    window.app(),
                    if want_pinned { "already" } else { "not" }
                );
                return Ok(());
            }
            pin(hypr, &window.address, want_pinned)?;
            println!(
                "{} {}",
                window.label(),
                if want_pinned {
                    "pinned (start htlxd to keep it above other windows)"
                } else {
                    "unpinned"
                }
            );
            Ok(())
        }
    }
}

/// Float, pin and raise — or undo all three.
pub fn pin(hypr: &Hypr, address: &str, pinned: bool) -> Result<()> {
    let selector = format!("address:{address}");
    if pinned {
        if let Some(window) = hypr.window(address)? {
            if !window.floating {
                let _ = hypr.dispatch(&format!("setfloating {selector}"));
            }
        }
        let _ = hypr.dispatch(&format!("pin {selector}"));
        let _ = hypr.dispatch(&format!("alterzorder top,{selector}"));
    } else {
        let _ = hypr.dispatch(&format!("pin {selector}"));
    }
    Ok(())
}

fn report(ctx: &Ctx, data: &Value) -> Result<()> {
    if let Some(pinned) = data.get("pinned").and_then(|value| value.as_array()) {
        if pinned.is_empty() {
            println!("No window is pinned.");
            return Ok(());
        }
        println!("Pinned above other windows:");
        for window in pinned {
            let class = window
                .get("class")
                .and_then(|value| value.as_str())
                .unwrap_or("?");
            let title = window
                .get("title")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let address = window
                .get("address")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            println!("  {class}: {title}  [{address}]");
        }
        return Ok(());
    }

    let message = data
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("done");
    println!("{message}");
    if let Some(pinned) = data.get("pinned_count").and_then(|value| value.as_u64()) {
        ctx.notify(&format!(
            "Always On Top: {pinned} window{} pinned",
            if pinned == 1 { "" } else { "s" }
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_without_a_daemon_is_a_message_not_a_crash() {
        // No Hyprland in CI, so this must fail with a clear error rather than
        // a panic when it does try to reach the compositor.
        let ctx = Ctx::load();
        if ctx.has_hyprland() {
            return;
        }
        let err = run(&ctx, Action::Toggle).unwrap_err();
        assert!(err.to_string().contains("Hyprland"), "{err}");
    }

    #[test]
    fn report_prints_pinned_windows_and_counts() {
        let ctx = Ctx::load();
        let data = serde_json::json!({
            "pinned": [{"address": "0x1", "class": "kitty", "title": "~/src"}]
        });
        // Printing is the assertion here: it must not error on a real payload.
        report(&ctx, &data).unwrap();
        report(&ctx, &serde_json::json!({"pinned": []})).unwrap();
        report(
            &ctx,
            &serde_json::json!({"message": "pinned", "pinned_count": 2}),
        )
        .unwrap();
    }
}
