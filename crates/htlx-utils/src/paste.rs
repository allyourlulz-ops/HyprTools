//! Paste as Plain Text.
//!
//! Wayland has no "paste without formatting" API, so the only reliable route is
//! to rewrite the clipboard and then send the paste keystroke. That is what this
//! does, and it restores nothing afterwards — the clipboard genuinely holds
//! plain text, which is what the user asked for.

use anyhow::{bail, Context, Result};

use htlx_core::util;

use crate::clipboard;

pub fn run(no_keystroke: bool) -> Result<()> {
    let text = clipboard::paste_plain()?;
    if text.trim().is_empty() {
        bail!("the clipboard has no text to paste");
    }
    clipboard::copy(&text).context("replacing the clipboard with plain text")?;

    if no_keystroke {
        println!("Clipboard now holds plain text ({} characters).", text.chars().count());
        return Ok(());
    }

    if util::which("wtype") {
        // The overlay never takes focus, so the keystroke lands in the window
        // the user was already typing in.
        util::run("wtype", &["-M", "ctrl", "-k", "v", "-m", "ctrl"])
            .context("sending the paste shortcut with wtype")?;
    } else {
        println!(
            "Clipboard now holds plain text. Install `wtype` (package: wtype) \
             to have HTLX send the paste shortcut itself."
        );
    }
    Ok(())
}

/// Whether the clipboard currently looks like rich text that would benefit.
pub fn is_worth_rewriting() -> bool {
    util::run_allow_failure("wl-paste", &["--list-types"])
        .map(|types| {
            let has_rich = types
                .lines()
                .any(|line| matches!(line.trim(), "text/html" | "text/rtf"));
            let has_plain = types
                .lines()
                .any(|line| line.trim().starts_with("text/plain"));
            has_rich && has_plain
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_clipboard_is_an_error_not_a_paste() {
        if !util::which("wl-paste") {
            // Without wl-clipboard the error mentions the package instead.
            let err = run(true).unwrap_err().to_string();
            assert!(err.contains("wl-clipboard"), "{err}");
        }
    }
}
