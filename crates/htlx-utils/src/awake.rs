//! Awake: keep the session up without touching power settings.
//!
//! The mechanism is a logind inhibitor held by a child process, so the
//! inhibitor disappears the moment the child does — including when HTLX
//! crashes. `systemd-inhibit ... sleep N` gives a timed inhibitor for free.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use htlx_core::{paths, util};

use crate::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Until turned off.
    Indefinite,
    /// For a number of minutes.
    Timed(u32),
    /// Also ignore the lid switch.
    Lid,
}

impl Mode {
    pub fn parse(name: &str, minutes: Option<u32>) -> Result<Mode> {
        match name.to_ascii_lowercase().as_str() {
            "indefinite" | "forever" | "on" => Ok(Mode::Indefinite),
            "timed" | "minutes" => match minutes {
                Some(m) if m > 0 => Ok(Mode::Timed(m)),
                Some(_) => bail!("--minutes must be at least 1"),
                None => bail!("timed mode needs --minutes <n>"),
            },
            "lid" => Ok(Mode::Lid),
            other => bail!("unknown mode `{other}`: use indefinite, timed or lid"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Indefinite => "indefinite",
            Mode::Timed(_) => "timed",
            Mode::Lid => "lid",
        }
    }

    pub fn minutes(self) -> Option<u32> {
        match self {
            Mode::Timed(minutes) => Some(minutes),
            _ => None,
        }
    }

    pub fn describe(self) -> String {
        match self {
            Mode::Indefinite => "awake until turned off".into(),
            Mode::Timed(minutes) => format!("awake for {minutes} minutes"),
            Mode::Lid => "awake, even with the lid closed".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    On(Mode),
    Off,
    Toggle,
    Status,
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    if let Some(mut client) = ctx.daemon() {
        let (command, args) = match action {
            Action::On(mode) => (
                "awake.on",
                json!({"mode": mode.as_str(), "minutes": mode.minutes()}),
            ),
            Action::Off => ("awake.off", Value::Null),
            Action::Toggle => ("awake.toggle", Value::Null),
            Action::Status => ("awake.status", Value::Null),
        };
        let data = client
            .call(command, args)
            .with_context(|| format!("asking htlxd for `{command}`"))?;
        return report(&data);
    }

    match action {
        Action::Status => status_without_daemon(),
        Action::Off => stop_without_daemon(),
        Action::On(mode) => start_without_daemon(mode),
        Action::Toggle => {
            if running_pid().is_some() {
                stop_without_daemon()
            } else {
                start_without_daemon(Mode::Indefinite)
            }
        }
    }
}

fn report(data: &Value) -> Result<()> {
    let message = data
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("done");
    println!("{message}");
    if let Some(until) = data.get("until").and_then(|value| value.as_str()) {
        println!("Until {until}.");
    }
    Ok(())
}

pub fn pid_file() -> PathBuf {
    paths::runtime_dir().join("awake.pid")
}

fn running_pid() -> Option<i32> {
    let text = std::fs::read_to_string(pid_file()).ok()?;
    let pid: i32 = text.trim().parse().ok()?;
    // Signal 0 only checks that the process exists.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    alive.then_some(pid)
}

fn start_without_daemon(mode: Mode) -> Result<()> {
    if let Some(pid) = running_pid() {
        println!("Already awake (inhibitor pid {pid}). Use `htlx awake off` first.");
        return Ok(());
    }
    util::require_tool("systemd-inhibit", "systemd")?;

    let what = match mode {
        Mode::Lid => "idle:sleep:handle-lid-switch",
        _ => "idle:sleep",
    };
    let duration = match mode {
        Mode::Timed(minutes) => (minutes as u64 * 60).to_string(),
        _ => "infinity".to_string(),
    };

    let child = std::process::Command::new("systemd-inhibit")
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
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("starting systemd-inhibit")?;

    std::fs::write(pid_file(), child.id().to_string())
        .with_context(|| format!("writing {}", pid_file().display()))?;
    println!("{}.", capitalise(&mode.describe()));
    println!("Stop with `htlx awake off`.");
    Ok(())
}

fn stop_without_daemon() -> Result<()> {
    match running_pid() {
        Some(pid) => {
            // SIGTERM ends the `sleep` child, which releases the inhibitor.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let _ = std::fs::remove_file(pid_file());
            println!("Awake turned off.");
            Ok(())
        }
        None => {
            let _ = std::fs::remove_file(pid_file());
            println!("Already off.");
            Ok(())
        }
    }
}

fn status_without_daemon() -> Result<()> {
    match running_pid() {
        Some(pid) => println!("Awake is on (inhibitor pid {pid})."),
        None => println!("Awake is off."),
    }
    let config = htlx_core::Config::load();
    let schedules = htlx_core::schedule::schedules(&config);
    let (weekday, minute) = htlx_core::schedule::local_now();
    let active = htlx_core::schedule::active_names(&schedules, weekday, minute);
    if !active.is_empty() {
        println!("Schedule {} is in effect.", active.join(", "));
    }
    if util::which("systemd-inhibit") {
        if let Ok(list) = util::run_allow_failure("systemd-inhibit", &["--list"]) {
            for line in list.lines().filter(|line| line.contains("HTLX")) {
                println!("  {line}");
            }
        }
    }
    Ok(())
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse_and_describe_themselves() {
        assert_eq!(Mode::parse("indefinite", None).unwrap(), Mode::Indefinite);
        assert_eq!(Mode::parse("timed", Some(30)).unwrap(), Mode::Timed(30));
        assert_eq!(Mode::parse("LID", None).unwrap(), Mode::Lid);
        assert!(Mode::parse("timed", None).is_err());
        assert!(Mode::parse("timed", Some(0)).is_err());
        assert!(Mode::parse("forever-ish", None).is_err());
        assert_eq!(Mode::Timed(45).describe(), "awake for 45 minutes");
    }

    #[test]
    fn timed_mode_serialises_its_minutes() {
        assert_eq!(Mode::Timed(90).minutes(), Some(90));
        assert_eq!(Mode::Lid.minutes(), None);
        assert_eq!(Mode::Timed(90).as_str(), "timed");
    }

    #[test]
    fn status_without_a_daemon_never_errors() {
        let ctx = Ctx::load();
        // Even with no inhibitor running, status is an answer, not a failure.
        status_without_daemon().unwrap();
        let _ = ctx;
    }

    #[test]
    fn capitalise_only_touches_the_first_letter() {
        assert_eq!(capitalise("awake for 5 minutes"), "Awake for 5 minutes");
        assert_eq!(capitalise(""), "");
    }
}
