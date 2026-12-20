//! The HTLX settings dashboard.
//!
//! One window: every utility on the left with an enable switch, that utility's
//! shortcut and options on the right. Changes are written to
//! `~/.config/htlx/config.toml` immediately and pushed to the daemon, so the
//! switch is the whole interaction — there is no Apply button to forget.

mod app;
mod fields;

fn main() -> std::process::ExitCode {
    match app::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("htlx-settings: {err:#}");
            std::process::ExitCode::from(1)
        }
    }
}
