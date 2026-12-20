//! `htlx` — the single front door for every HTLX utility.
//!
//! Each utility is also reachable directly, and every one of them works without
//! the daemon running. The daemon is for the things a one-shot process cannot
//! hold: pins, inhibitors, watchers.

mod cli;
mod config_cmd;
mod snapshot;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};

use htlx_core::util::{self, MissingTool};
use htlx_core::{ipc, module, paths, Config};
use htlx_hypr::binds;
use htlx_utils::{
    accent, aot, awake, cliphist, colorpicker, doctor, fancyzones, guide, hosts, keyboard,
    locksmith, mouse, mwb, ocr, paste, preview, registry, renamer, resizer, ruler, run, vc_mute,
    zoomit, Ctx,
};

use crate::cli::Args;

const EXIT_DATA: u8 = 65;
const EXIT_UNAVAILABLE: u8 = 69;

fn main() -> ExitCode {
    let items: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&items) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if let Some(missing) = err.downcast_ref::<MissingTool>() {
                eprintln!("htlx: {missing}");
                eprintln!("htlx: install it, or turn this utility off in the dashboard");
                return ExitCode::from(EXIT_UNAVAILABLE);
            }
            eprintln!("htlx: {err:#}");
            ExitCode::from(1)
        }
    }
}

fn dispatch(items: &[String]) -> Result<()> {
    let Some(first) = items.first() else {
        print_usage();
        return Ok(());
    };
    let rest = &items[1..];
    // `htlx <utility> --help` prints that utility's help rather than running it.
    // Checked before parsing so `--help` is never read as a value.
    if rest.iter().any(|item| item == "--help" || item == "-h") {
        print_utility_help(first);
        return Ok(());
    }
    let args = Args::parse(rest);

    match first.as_str() {
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        "version" | "--version" | "-V" => {
            println!("htlx {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "status" => status(&args),
        "doctor" => doctor_command(&args),
        "modules" => modules(),
        "enable" => set_enabled(&args, true),
        "disable" => set_enabled(&args, false),
        "shortcuts" => shortcuts(),
        "binds" => binds_command(&args),
        "config" => config_command(&args),
        "daemon" => daemon_command(&args),
        "settings" => settings(&args),
        // ---- utilities -------------------------------------------------
        "always-on-top" => {
            let ctx = Ctx::load();
            let action = match args.positional.first().map(String::as_str) {
                None | Some("toggle") => aot::Action::Toggle,
                Some("on") => aot::Action::On,
                Some("off") => aot::Action::Off,
                Some("list") => aot::Action::List,
                Some(other) => bail!("unknown always-on-top action `{other}`"),
            };
            aot::run(&ctx, action)
        }
        "awake" => awake_command(&args),
        "clipboard-history" => clipboard_history(&args),
        "color-picker" => color_picker(&args),
        "fancy-zones" => fancy_zones(&args),
        "preview" => preview_command(&args),
        "file-locksmith" => file_locksmith(&args),
        "hosts-editor" => hosts_command(&args),
        "image-resizer" => image_resizer(&args),
        "keyboard-manager" | "keyboard" => keyboard_command(&args),
        "mouse-utilities" => mouse_command(&args),
        "mouse-without-borders" => mwb_command(&args),
        "paste-plain-text" => paste::run(!args.has("no-keystroke")),
        "hypr-rename" => hypr_rename(&args),
        "run" => run_command(&args),
        "quick-accent" => quick_accent(&args),
        "registry-preview" => registry_command(&args),
        "screen-ruler" => screen_ruler(&args),
        "shortcut-guide" => guide::run(&Ctx::load()),
        "text-extractor" => text_extractor(&args),
        "video-conference-mute" => video_conference_mute(&args),
        "zoomit" => zoomit_command(&args),
        // Internal: the daemon spawns this to paint a click ripple.
        "mouse-ripple" => mouse_ripple(&args),
        other => {
            let suggestion = module::nearest(other);
            match suggestion {
                Some(near) => bail!("unknown command `{other}`. Did you mean `htlx {near}`?"),
                None => bail!("unknown command `{other}`. Run `htlx help`."),
            }
        }
    }
}

// ---------------------------------------------------------------- meta

/// How the daemon answered the `status` request.
enum DaemonReply {
    /// No daemon is running.
    NotRunning,
    /// The socket is there but the request did not come back.
    Unreachable(anyhow::Error),
    Running(serde_json::Value),
}

fn daemon_reply() -> DaemonReply {
    if !ipc::is_running() {
        return DaemonReply::NotRunning;
    }
    match ipc::Client::connect()
        .and_then(|mut client| client.call("status", serde_json::Value::Null))
    {
        Ok(status) => DaemonReply::Running(status),
        Err(err) => DaemonReply::Unreachable(err),
    }
}

fn status(args: &Args) -> Result<()> {
    let config = Config::load();
    let enabled = module::MODULES
        .iter()
        .filter(|entry| config.enabled(entry.id))
        .count();
    let daemon = daemon_reply();

    // `--json` and `--waybar` are one snapshot in two shapes. Both go out as a
    // single line, which is what jq and Waybar read.
    if args.has("json") || args.has("waybar") {
        let reply = match &daemon {
            DaemonReply::Running(status) => Some(status),
            _ => None,
        };
        let snapshot = snapshot::Snapshot::new(reply, enabled);
        let value = if args.has("waybar") {
            snapshot.waybar()
        } else {
            snapshot.compact()
        };
        println!("{}", serde_json::to_string(&value)?);
        return Ok(());
    }

    println!("HTLX {}", env!("CARGO_PKG_VERSION"));
    println!("  configuration: {}", paths::config_file().display());
    println!("  keybinds:      {}", paths::hypr_snippet().display());
    println!("  modules:       {enabled} of {} enabled", module::MODULES.len());

    match &daemon {
        DaemonReply::Running(status) => {
            println!("  daemon:        running");
            println!(
                "  pinned:        {}",
                status["pinned_count"].as_u64().unwrap_or(0)
            );
            let awake = &status["awake"];
            println!(
                "  awake:         {}",
                if awake["awake"].as_bool().unwrap_or(false) {
                    "on"
                } else {
                    "off"
                }
            );
        }
        DaemonReply::Unreachable(err) => println!("  daemon:        unreachable ({err})"),
        DaemonReply::NotRunning => {
            println!("  daemon:        not running (`systemctl --user start htlxd`)")
        }
    }

    match htlx_hypr::Hypr::connect() {
        Ok(hypr) => {
            let monitors = hypr.monitors().map(|list| list.len()).unwrap_or(0);
            println!("  Hyprland:      connected ({monitors} monitor(s))");
        }
        Err(_) => println!("  Hyprland:      not available"),
    }

    let issues = binds::check(&config);
    if !issues.is_empty() {
        println!();
        println!("{} shortcut problem(s): run `htlx binds check`", issues.len());
    }
    Ok(())
}

fn doctor_command(args: &Args) -> Result<()> {
    let config = Config::load();
    let all_ok = if args.has("json") {
        doctor::run_json(&config)
    } else {
        doctor::run(&config)
    };
    if !all_ok {
        std::process::exit(1);
    }
    Ok(())
}

fn modules() -> Result<()> {
    let config = Config::load();
    println!("{:<22} {:<6} {:<13} {:<18} {}", "MODULE", "ON", "MATURITY", "SHORTCUT", "TITLE");
    for entry in module::MODULES {
        println!(
            "{:<22} {:<6} {:<13} {:<18} {}",
            entry.id,
            if config.enabled(entry.id) { "yes" } else { "no" },
            entry.maturity.as_str(),
            if config.shortcut(entry.id).is_empty() {
                "—".to_string()
            } else {
                config.shortcut(entry.id)
            },
            entry.title
        );
    }
    Ok(())
}

fn set_enabled(args: &Args, enabled: bool) -> Result<()> {
    let Some(id) = args.positional.first() else {
        bail!("usage: htlx {} <module>", if enabled { "enable" } else { "disable" });
    };
    if module::find(id).is_none() {
        match module::nearest(id) {
            Some(near) => bail!("unknown module `{id}`. Did you mean `{near}`?"),
            None => bail!("unknown module `{id}`. Run `htlx modules`."),
        }
    }

    let mut config = Config::load();
    config.set_enabled(id, enabled);
    config.save()?;

    // Keep the keybind fragment in step, and tell the daemon.
    let report = binds::install(&config);
    if let Some(mut client) = ipc_running() {
        let _ = client.call("reload", serde_json::Value::Null);
    }

    println!("{id} {}.", if enabled { "enabled" } else { "disabled" });
    match report {
        Ok(report) => {
            if report.binds > 0 {
                println!("{} keybind(s) active.", report.binds);
            }
        }
        Err(err) => println!("Keybinds were not updated: {err}"),
    }
    Ok(())
}

fn shortcuts() -> Result<()> {
    let config = Config::load();
    println!("{:<22} {:<24} {}", "MODULE", "SHORTCUT", "STATUS");
    for (entry, shortcut) in config.keybinds() {
        let status = match binds::parse_shortcut(&shortcut) {
            Some(_) => "ok",
            None => "invalid",
        };
        println!("{:<22} {:<24} {}", entry.id, shortcut, status);
    }
    Ok(())
}

fn config_command(args: &Args) -> Result<()> {
    match args.positional.first().map(String::as_str) {
        Some("export") => {
            let Some(file) = args.positional.get(1) else {
                bail!("usage: htlx config export <file> [--force]");
            };
            config_cmd::export(std::path::Path::new(file), args.has("force"))?;
            println!("Exported configuration to {file}.");
            Ok(())
        }
        Some("import") => {
            let Some(file) = args.positional.get(1) else {
                bail!("usage: htlx config import <file>");
            };
            config_cmd::import(std::path::Path::new(file))?;
            println!("Imported configuration from {file}.");
            Ok(())
        }
        _ => bail!("usage: htlx config export <file> [--force] | htlx config import <file>"),
    }
}

fn binds_command(args: &Args) -> Result<()> {
    let config = Config::load();
    match args.positional.first().map(String::as_str) {
        None | Some("install") => {
            let report = binds::install(&config)?;
            println!("Wrote {} ({} bind(s)).", report.snippet.display(), report.binds);
            if report.added_source {
                println!(
                    "Added `source = {}` to hyprland.conf.",
                    report.snippet.display()
                );
                if let Some(backup) = &report.backup {
                    println!("Previous file kept at {}.", backup.display());
                }
                println!("Log out and back in, or start a new Hyprland session, if the binds do not appear.");
            }
            if report.reloaded {
                println!("Hyprland reloaded its configuration.");
            } else {
                println!("Run `hyprctl reload` to apply the binds now.");
            }
            Ok(())
        }
        Some("remove") => {
            if binds::remove()? {
                println!("Removed the HTLX keybind fragment and its `source` line.");
            } else {
                println!("Nothing to remove.");
            }
            Ok(())
        }
        Some("check") => {
            let issues = binds::check(&config);
            let conflicts = htlx_hypr::Hypr::connect()
                .ok()
                .and_then(|hypr| hypr.binds().ok())
                .map(|existing| binds::conflicts(&config, &existing))
                .unwrap_or_default();

            if issues.is_empty() && conflicts.is_empty() {
                println!("All shortcuts are valid and do not collide with existing binds.");
                return Ok(());
            }
            for issue in &issues {
                println!("{}: {} ({})", issue.module, issue.shortcut, issue.problem);
            }
            for conflict in &conflicts {
                println!(
                    "{}: {} is already bound to {}",
                    conflict.module, conflict.shortcut, conflict.existing
                );
            }
            std::process::exit(EXIT_DATA as i32);
        }
        Some("conflicts") => {
            let existing = htlx_hypr::Hypr::connect()
                .context("conflict checking needs Hyprland")?
                .binds()?;
            let conflicts = binds::conflicts(&config, &existing);
            if conflicts.is_empty() {
                println!("No conflicts with existing Hyprland binds.");
                return Ok(());
            }
            for conflict in conflicts {
                println!(
                    "{}: {} collides with {}",
                    conflict.module, conflict.shortcut, conflict.existing
                );
            }
            std::process::exit(EXIT_DATA as i32);
        }
        Some(other) => bail!("unknown binds action `{other}`: use install, remove, check or conflicts"),
    }
}

fn daemon_command(args: &Args) -> Result<()> {
    match args.positional.first().map(String::as_str) {
        None | Some("start") => {
            if ipc::is_running() {
                println!("htlxd is already running.");
                return Ok(());
            }
            // Prefer systemd, which restarts it after a crash and logs properly.
            if util::which("systemctl") {
                let status = std::process::Command::new("systemctl")
                    .args(["--user", "start", "htlxd"])
                    .status();
                if let Ok(status) = status {
                    if status.success() && ipc::is_running() {
                        println!("htlxd started.");
                        return Ok(());
                    }
                }
            }
            let binary = std::env::current_exe()
                .ok()
                .map(|path| path.with_file_name("htlxd"))
                .filter(|path| path.exists())
                .unwrap_or_else(|| PathBuf::from("htlxd"));
            util::spawn(&binary.to_string_lossy(), &[])?;
            for _ in 0..40 {
                if ipc::is_running() {
                    println!("htlxd started.");
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            bail!("htlxd did not come up; run `htlxd run` in a terminal to see why")
        }
        Some("stop") => {
            if !ipc::is_running() {
                println!("htlxd is not running.");
                return Ok(());
            }
            ipc::Client::connect()?.call("shutdown", serde_json::Value::Null)?;
            println!("htlxd stopping.");
            Ok(())
        }
        Some("status") => {
            if !ipc::is_running() {
                println!("htlxd is not running.");
                return Ok(());
            }
            let status = ipc::Client::connect()?.call("status", serde_json::Value::Null)?;
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(())
        }
        Some(other) => bail!("unknown daemon action `{other}`: use start, stop or status"),
    }
}

fn settings(args: &Args) -> Result<()> {
    let _ = args;
    let binary = std::env::current_exe()
        .ok()
        .map(|path| path.with_file_name("htlx-settings"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from("htlx-settings"));
    util::spawn(&binary.to_string_lossy(), &[])
        .context("opening the dashboard — is htlx-settings installed?")?;
    Ok(())
}

// ---------------------------------------------------------------- utilities

fn awake_command(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let mode = match args.value_any(&["mode", "m"]) {
        Some(mode) => awake::Mode::parse(mode, args.number("minutes"))?,
        None if args.has("lid") => awake::Mode::Lid,
        None if args.has("timed") => awake::Mode::parse("timed", args.number("minutes"))?,
        None => awake::Mode::Indefinite,
    };

    let action = match args.positional.first().map(String::as_str) {
        None | Some("on") => awake::Action::On(mode),
        Some("off") => awake::Action::Off,
        Some("toggle") => awake::Action::Toggle,
        Some("status") => awake::Action::Status,
        Some(other) => bail!("unknown awake action `{other}`: use on, off, toggle or status"),
    };
    awake::run(&ctx, action)
}

fn clipboard_history(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("pick") => cliphist::Action::Pick,
        Some("watch") => cliphist::Action::Watch,
        // Internal: started by `wl-paste --watch`.
        Some("capture") => cliphist::Action::Capture,
        Some(other) => {
            bail!("unknown clipboard-history action `{other}`: pick, watch or capture")
        }
    };
    cliphist::run(&ctx, action)
}

fn color_picker(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let format = match args.value_any(&["format", "f"]) {
        Some(name) => colorpicker::Format::parse(name)
            .with_context(|| format!("unknown format `{name}`: hex, rgb, hsl, hsv or cmyk"))?,
        None => colorpicker::Format::Hex,
    };
    let point = match args.value("point") {
        Some(text) => Some(parse_point(text)?),
        None => None,
    };
    let copy = match point {
        Some(_) => args.has("copy"),
        None => !args.has("no-copy"),
    };

    colorpicker::run(&ctx, colorpicker::Options { format, point, copy })
}

fn parse_point(text: &str) -> Result<(f64, f64)> {
    let (x, y) = text
        .split_once(',')
        .with_context(|| format!("`{text}` is not a point: use X,Y"))?;
    Ok((
        x.trim().parse().context("point x")?,
        y.trim().parse().context("point y")?,
    ))
}

fn fancy_zones(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("pick") => fancyzones::Action::Pick,
        Some("list") => fancyzones::Action::List,
        Some("next") => fancyzones::Action::Next,
        Some("prev") => fancyzones::Action::Prev,
        Some("send") => {
            let index: usize = args
                .positional
                .get(1)
                .context("send needs a zone number: `htlx fancy-zones send 2`")?
                .parse()
                .context("the zone must be a number")?;
            if index == 0 {
                bail!("zones are numbered from 1");
            }
            fancyzones::Action::Send(index - 1)
        }
        Some("use") => {
            let id = args
                .positional
                .get(1)
                .context("use needs a layout id: `htlx fancy-zones use grid-2x2`")?;
            fancyzones::Action::Use(id.clone())
        }
        Some("edit") => fancyzones::Action::Edit {
            name: args.value("name").map(str::to_string),
            from: args
                .value_any(&["from", "layout"])
                .map(str::to_string),
        },
        Some("capture") => fancyzones::Action::Capture,
        Some("drag-snap") => fancyzones::Action::DragSnap {
            address: args
                .value("address")
                .context("drag-snap needs --address: it is started by the daemon")?
                .to_string(),
        },
        Some("place") => fancyzones::Action::Place {
            address: args
                .value("address")
                .context("place needs --address: it is started by the daemon")?
                .to_string(),
            zone: args
                .number("zone")
                .context("place needs --zone N: it is started by the daemon")?,
            layout: args.value("layout").map(str::to_string),
        },
        Some(other) => bail!(
            "unknown fancy-zones action `{other}`: pick, send N, next, prev, list, use ID, edit, capture, drag-snap, place"
        ),
    };
    fancyzones::run(&ctx, action)
}

fn preview_command(args: &Args) -> Result<()> {
    let file = args
        .positional
        .first()
        .context("preview needs a file: `htlx preview notes.md`")?;
    preview::run(
        PathBuf::from(file),
        preview::Options {
            json: args.has("json"),
            dpi: args.number("dpi").unwrap_or(110),
        },
    )
}

fn file_locksmith(args: &Args) -> Result<()> {
    let mut targets: Vec<PathBuf> = args
        .positional
        .iter()
        .filter(|item| !item.starts_with('-'))
        .map(PathBuf::from)
        .collect();
    if targets.is_empty() {
        bail!("file-locksmith needs at least one path");
    }
    let kill = args.number::<i32>("kill");
    let action = if args.has("gui") {
        locksmith::Action::Gui
    } else {
        locksmith::Action::List {
            kill,
            force: args.has("force") || args.has("9"),
        }
    };
    targets.sort();
    locksmith::run(targets, action)
}

fn hosts_command(args: &Args) -> Result<()> {
    let action = match args.positional.first().map(String::as_str) {
        None | Some("gui") if args.positional.is_empty() => hosts::Action::Gui,
        Some("show") => hosts::Action::Show,
        Some("validate") => hosts::Action::Validate,
        Some("add") => {
            let ip = args
                .positional
                .get(1)
                .context("add needs an address: `htlx hosts-editor add 10.0.0.5 dev.local`")?
                .clone();
            let names: Vec<String> = args.positional[2..].to_vec();
            if names.is_empty() {
                bail!("add needs at least one hostname");
            }
            hosts::Action::Add { ip, names }
        }
        Some("remove") => {
            let hostname = args
                .positional
                .get(1)
                .context("remove needs a hostname")?
                .clone();
            hosts::Action::Remove { hostname }
        }
        Some("gui") => hosts::Action::Gui,
        Some(other) => bail!("unknown hosts-editor action `{other}`: show, validate, add, remove or gui"),
    };
    if matches!(&action, hosts::Action::Gui) {
        // A GUI window needs a display; say so plainly instead of a GTK panic.
        if std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("DISPLAY").is_none()
        {
            bail!("the hosts editor's window needs a graphical session; use `htlx hosts-editor show`");
        }
    }
    hosts::run(action)
}

fn image_resizer(args: &Args) -> Result<()> {
    let files: Vec<PathBuf> = args
        .positional
        .iter()
        .filter(|item| !item.starts_with('-'))
        .map(PathBuf::from)
        .collect();
    if files.is_empty() {
        bail!("image-resizer needs at least one file: `htlx image-resizer -w 50% photo.jpg`");
    }

    let size_text = if let Some(percent) = args.value_any(&["percent", "p"]) {
        format!("{percent}%")
    } else if let Some(width) = args.value_any(&["width", "w"]) {
        match args.value_any(&["height", "h"]) {
            Some(height) => format!("{width}x{height}"),
            None => width.to_string(),
        }
    } else if let Some(height) = args.value_any(&["height", "h"]) {
        format!("x{height}")
    } else {
        bail!("give a size with -w, -h or -p (50%)");
    };
    let size = resizer::Size::parse(&size_text)?;

    let options = resizer::Options {
        suffix: args.value("suffix").unwrap_or("_resized").to_string(),
        out_dir: args.value_any(&["out", "o"]).map(PathBuf::from),
        format: args.value_any(&["format", "f"]).map(|value| value.to_string()),
        quality: args.number("quality").unwrap_or(90),
        replace: args.has("replace"),
    };
    resizer::run(&files, size, &options)
}

fn keyboard_command(args: &Args) -> Result<()> {
    let mut config = Config::load();
    if args.positional.first().map(String::as_str) == Some("profile") {
        return keyboard_profile(&mut config, args);
    }
    let action = match args.positional.first().map(String::as_str) {
        None | Some("list") => keyboard::Action::List,
        Some("apply") => keyboard::Action::Apply,
        Some("listen") => keyboard::Action::Listen,
        Some(other) => bail!("unknown keyboard-manager action `{other}`: list, apply, listen or profile"),
    };
    keyboard::run(&config, action)
}

fn keyboard_profile(config: &mut Config, args: &Args) -> Result<()> {
    if args.has("list") {
        return keyboard::list_profiles(config);
    }
    let Some(name) = args.positional.get(1) else {
        bail!("usage: htlx keyboard profile <name>, or htlx keyboard profile --list");
    };
    keyboard::switch_profile(config, name)
}

fn mouse_command(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("find") => mouse::Action::Find,
        Some("highlight") => mouse::Action::Highlight,
        Some("crosshair") | Some("crosshairs") => mouse::Action::Crosshair,
        Some("hide") => mouse::Action::Hide,
        Some("status") => mouse::Action::Status,
        Some(other) => bail!("unknown mouse-utilities action `{other}`: find, highlight, crosshair, hide, status"),
    };
    mouse::run(&ctx, action)
}

fn mwb_command(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("status") => mwb::Action::Status,
        Some("host") => {
            let port = args
                .number("port")
                .or_else(|| ctx.module("mouse-without-borders").options.get("port").and_then(|value| value.as_integer()).map(|value| value as u16))
                .unwrap_or(24_800);
            mwb::Action::Host { port }
        }
        Some("join") => {
            let address = args
                .positional
                .get(1)
                .context("join needs an address: `htlx mouse-without-borders join 192.168.1.20`")?
                .clone();
            mwb::Action::Join { address }
        }
        // Internal: started by host and join to name the machine that now has
        // control.
        Some("announce") => mwb::Action::Announce {
            name: args
                .positional
                .get(1)
                .context("announce needs the name of the machine that has control")?
                .clone(),
        },
        Some(other) => bail!("unknown mouse-without-borders action `{other}`: host, join, announce or status"),
    };
    mwb::run(&ctx, action)
}

fn hypr_rename(args: &Args) -> Result<()> {
    if args.has("undo") {
        renamer::undo()?;
        return Ok(());
    }
    let targets: Vec<PathBuf> = args
        .positional
        .iter()
        .filter(|item| !item.starts_with('-'))
        .map(PathBuf::from)
        .collect();
    if targets.is_empty() {
        bail!("hypr-rename needs files or a directory");
    }
    if let Some(name) = args.value("preset") {
        let config = Config::load();
        let saved = renamer::presets(&config.module("hypr-rename").options);
        let Some(preset) = renamer::find(&saved, name) else {
            bail!("{}", renamer::unknown_preset(name, &saved));
        };
        let options = preset.options(
            args.has("recursive"),
            args.has("apply"),
            args.number("number-from"),
        );
        return renamer::run(targets, options);
    }
    let pattern = args
        .value_any(&["search", "s", "pattern"])
        .context("hypr-rename needs -s <search> or --preset NAME")?
        .to_string();
    let options = renamer::Options {
        pattern,
        replacement: args.value_any(&["replace", "r"]).unwrap_or("").to_string(),
        regex: args.has("regex"),
        ignore_case: args.has("ignore-case") || args.has("i"),
        recursive: args.has("recursive"),
        apply: args.has("apply"),
        number_from: args.number("number-from"),
    };
    renamer::run(targets, options)
}

fn run_command(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    run::run(
        &ctx,
        run::Options {
            query: args.value_any(&["query", "q"]).map(|value| value.to_string()),
            stdout: args.has("stdout"),
            limit: args.number("limit").unwrap_or(20),
        },
    )
}

fn quick_accent(args: &Args) -> Result<()> {
    if args.has("listen") {
        return accent::listen();
    }
    let ctx = Ctx::load();
    accent::run(
        &ctx,
        accent::Options {
            out: args.value_any(&["out", "o"]).map(PathBuf::from),
            base: args
                .value_any(&["base", "b"])
                .and_then(|value| value.chars().next()),
        },
    )
}

fn registry_command(args: &Args) -> Result<()> {
    let path = args.value("path").unwrap_or("/").to_string();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("show") => registry::Action::Show { path },
        Some("preview") => {
            let file = args
                .positional
                .get(1)
                .context("preview needs a file: `htlx registry-preview preview settings.txt`")?;
            registry::Action::Preview {
                file: PathBuf::from(file),
                path,
            }
        }
        Some("apply") => {
            let file = args
                .positional
                .get(1)
                .context("apply needs a file")?;
            registry::Action::Apply {
                file: PathBuf::from(file),
                path,
            }
        }
        Some(other) => bail!("unknown registry-preview action `{other}`: show, preview or apply"),
    };
    registry::run(action)
}

fn screen_ruler(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    ruler::run(
        &ctx,
        ruler::Options {
            copy: args.has("copy"),
            snap_radius: args.number("radius").unwrap_or(8),
            snap_threshold: args.number::<f64>("threshold").unwrap_or(24.0),
        },
    )
}

fn text_extractor(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let language = args
        .value_any(&["language", "lang", "l"])
        .unwrap_or("eng")
        .to_string();
    ocr::run(
        &ctx,
        ocr::Options {
            language,
            copy: !args.has("no-copy"),
            stdout: !args.has("no-stdout"),
        },
    )
}

fn video_conference_mute(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("toggle") | Some("both") => vc_mute::Action::Toggle(vc_mute::Target::Both),
        Some("status") => vc_mute::Action::Status,
        Some("mic") => vc_mute::Action::Toggle(vc_mute::Target::Mic),
        Some("camera") => vc_mute::Action::Toggle(vc_mute::Target::Camera),
        Some("mute") => vc_mute::Action::SetMuted { muted: true },
        Some("unmute") => vc_mute::Action::SetMuted { muted: false },
        Some(other) => bail!(
            "unknown video-conference-mute action `{other}`: toggle, mic, camera, mute, unmute, status"
        ),
    };
    vc_mute::run(&ctx, action)
}

fn zoomit_command(args: &Args) -> Result<()> {
    let ctx = Ctx::load();
    let action = match args.positional.first().map(String::as_str) {
        None | Some("zoom") => zoomit::Action::Zoom,
        Some("draw") => zoomit::Action::Draw,
        Some("record") => zoomit::Action::Record,
        Some("stop") => zoomit::Action::Stop,
        Some("status") => zoomit::Action::Status,
        Some(other) => bail!("unknown zoomit action `{other}`: zoom, draw, record, stop, status"),
    };
    zoomit::run(&ctx, action)
}

/// Paint one click ripple. Called by the daemon, not by users.
fn mouse_ripple(args: &Args) -> Result<()> {
    let x = args.number::<f64>("x").context("ripple needs --x")?;
    let y = args.number::<f64>("y").context("ripple needs --y")?;
    let button = args.number::<u16>("button").unwrap_or(0x110);
    mouse::ripple(x, y, button)
}

fn ipc_running() -> Option<ipc::Client> {
    if !ipc::is_running() {
        return None;
    }
    ipc::Client::connect().ok()
}

fn print_usage() {
    println!("HTLX {} — HyprToys for Linux", env!("CARGO_PKG_VERSION"));
    println!();
    println!("USAGE");
    println!("  htlx <utility> [options]      run a utility");
    println!("  htlx status                   configuration, daemon and Hyprland state");
    println!("  htlx status --json|--waybar   the same status as one JSON line, for scripts or Waybar");
    println!("  htlx settings                 open the dashboard");
    println!();
    println!("SETUP");
    println!("  htlx enable <module>          turn a utility on (and bind its shortcut)");
    println!("  htlx disable <module>         turn it off");
    println!("  htlx modules                  list every utility and its state");
    println!("  htlx shortcuts                list the configured shortcuts");
    println!("  htlx doctor [--json]          check the setup, with the fix for anything missing");
    println!("  htlx binds install            write the Hyprland keybind fragment");
    println!("  htlx binds check              validate shortcuts and find collisions");
    println!("  htlx daemon start|stop|status background service");
    println!();
    println!("UTILITIES");
    for entry in module::MODULES {
        println!(
            "  {:<22} {:<12} {}",
            entry.id,
            entry.maturity.as_str(),
            entry.title
        );
    }
    println!();
    println!("Every utility also works without the daemon. Run `htlx <utility> --help`");
    println!("for its options, or read docs/MODULES.md.");
}

fn print_utility_help(id: &str) {
    let id = if id == "keyboard" { "keyboard-manager" } else { id };
    let Some(entry) = module::find(id) else {
        println!("No utility called `{id}`. Run `htlx help`.");
        return;
    };
    println!("{} — {}", entry.title, entry.maturity);
    println!();
    println!("{}", entry.summary);
    println!();
    println!("Enabled:   {}", if Config::load().enabled(entry.id) { "yes" } else { "no" });
    let shortcut = Config::load().shortcut(entry.id);
    println!(
        "Shortcut:  {}",
        if shortcut.is_empty() { "none".to_string() } else { shortcut }
    );
    if !entry.needs.is_empty() {
        println!("Needs:     {}", entry.needs.join(", "));
    }
    println!();
    println!("Run `htlx {id}` to use it. Options are listed in docs/MODULES.md.");
}
