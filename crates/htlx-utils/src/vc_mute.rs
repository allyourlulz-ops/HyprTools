//! Video Conference Mute.
//!
//! The microphone is a first-class PipeWire/PulseAudio concept, so muting is
//! exact: `wpctl set-mute @DEFAULT_AUDIO_SOURCE@`. The camera is not — Linux has
//! no supported per-application camera switch — so this module does the honest
//! thing: it runs the command the user configured (by default, unloading the
//! UVC driver through pkexec) and says clearly what it is doing.

use anyhow::{bail, Context, Result};

use htlx_core::util;

use crate::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Mic,
    Camera,
    Both,
}

impl Target {
    pub fn parse(text: &str) -> Result<Target> {
        match text.to_ascii_lowercase().as_str() {
            "mic" | "microphone" => Ok(Target::Mic),
            "camera" | "cam" => Ok(Target::Camera),
            "both" | "all" => Ok(Target::Both),
            other => bail!("unknown target `{other}`: use mic, camera or both"),
        }
    }
}

/// `Volume: 0.90 [MUTED]` → true
pub fn parse_wpctl_muted(output: &str) -> bool {
    output.contains("[MUTED]")
}

pub fn mic_muted() -> Result<bool> {
    util::require_tool("wpctl", "wireplumber")?;
    let output = util::run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"])?;
    Ok(parse_wpctl_muted(&output))
}

pub fn set_mic_muted(muted: bool) -> Result<()> {
    util::require_tool("wpctl", "wireplumber")?;
    util::run(
        "wpctl",
        &[
            "set-mute",
            "@DEFAULT_AUDIO_SOURCE@",
            if muted { "1" } else { "0" },
        ],
    )?;
    Ok(())
}

/// Whether the camera looks blocked: the UVC driver is not loaded.
pub fn camera_blocked() -> bool {
    !std::path::Path::new("/sys/module/uvcvideo").exists()
}

fn run_camera_command(command: &str) -> Result<()> {
    if command.trim().is_empty() {
        bail!("no camera command configured");
    }
    // A user-provided shell command: they chose it in the module options, and
    // it is the only way to express "unload this driver" across distributions.
    let status = std::process::Command::new("sh")
        .args(["-c", command])
        .status()
        .with_context(|| format!("running the camera command: {command}"))?;
    if !status.success() {
        bail!("the camera command failed with {status}: {command}");
    }
    Ok(())
}

pub enum Action {
    Status,
    Toggle(Target),
    SetMuted { muted: bool },
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    let module = ctx.module("video-conference-mute");
    let block_command = module.str_or(
        "camera_block_command",
        "pkexec modprobe -r uvcvideo",
    );
    let unblock_command = module.str_or("camera_unblock_command", "pkexec modprobe uvcvideo");

    match action {
        Action::Status => {
            if util::which("wpctl") {
                let muted = mic_muted().unwrap_or(false);
                println!("Microphone: {}", if muted { "muted" } else { "live" });
            } else {
                println!("Microphone: unknown (wpctl is not installed)");
            }
            println!(
                "Camera: {}",
                if camera_blocked() { "blocked" } else { "available" }
            );
            Ok(())
        }
        Action::SetMuted { muted } => {
            set_mic_muted(muted)?;
            println!("Microphone {}.", if muted { "muted" } else { "unmuted" });
            Ok(())
        }
        Action::Toggle(target) => {
            let mut messages = Vec::new();

            if matches!(target, Target::Mic | Target::Both) && util::which("wpctl") {
                let muted = mic_muted().unwrap_or(false);
                set_mic_muted(!muted)?;
                messages.push(format!(
                    "microphone {}",
                    if muted { "unmuted" } else { "muted" }
                ));
            }

            if matches!(target, Target::Camera | Target::Both) {
                let blocked = camera_blocked();
                let command = if blocked { &unblock_command } else { &block_command };
                match run_camera_command(command) {
                    Ok(()) => messages.push(format!(
                        "camera {}",
                        if blocked { "unblocked" } else { "blocked" }
                    )),
                    Err(err) => {
                        // A camera that cannot be toggled must not stop the mic.
                        eprintln!("htlx: camera not changed: {err}");
                        eprintln!(
                            "htlx: set `camera_block_command` in config.toml to whatever \
                             disables your camera"
                        );
                    }
                }
            }

            if messages.is_empty() {
                bail!("nothing to change: install `wpctl` (wireplumber) for microphone control");
            }
            let summary = messages.join(", ");
            println!("{summary}.");
            ctx.notify(&format!("Video Conference Mute: {summary}"));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_output() {
        assert!(parse_wpctl_muted("Volume: 0.90 [MUTED]"));
        assert!(!parse_wpctl_muted("Volume: 0.90"));
        assert!(!parse_wpctl_muted("Volume: 1.00"));
    }

    #[test]
    fn targets_parse() {
        assert_eq!(Target::parse("mic").unwrap(), Target::Mic);
        assert_eq!(Target::parse("CAMERA").unwrap(), Target::Camera);
        assert_eq!(Target::parse("both").unwrap(), Target::Both);
        assert!(Target::parse("speaker").is_err());
    }

    #[test]
    fn empty_camera_command_is_refused() {
        let err = run_camera_command("  ").unwrap_err().to_string();
        assert!(err.contains("no camera command"), "{err}");
    }
}
