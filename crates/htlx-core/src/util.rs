//! Small process and time helpers used across the suite.

use std::io::{BufRead, Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};

/// A required external tool is not installed.
///
/// The CLI turns this into exit code 69 (EX_UNAVAILABLE) and a one-line message
/// naming the package, so a keybinding failure is self-explanatory.
#[derive(Debug)]
pub struct MissingTool {
    pub bin: String,
    pub package: String,
}

impl std::fmt::Display for MissingTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.bin == self.package {
            write!(f, "{} is not installed", self.bin)
        } else {
            write!(f, "{} is not installed (package: {})", self.bin, self.package)
        }
    }
}

impl std::error::Error for MissingTool {}

pub fn require_tool(bin: &str, package: &str) -> Result<()> {
    if which(bin) {
        Ok(())
    } else {
        Err(MissingTool {
            bin: bin.to_string(),
            package: package.to_string(),
        }
        .into())
    }
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// Is `bin` on `PATH` (or an absolute path that exists and is executable)?
pub fn which(bin: &str) -> bool {
    if bin.contains('/') {
        return is_executable(Path::new(bin));
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| is_executable(&dir.join(bin)))
}

/// Run a command to completion and return trimmed stdout, failing on a
/// non-zero exit.
pub fn run(bin: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("running `{bin}` — is it installed?"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        if stderr.is_empty() {
            bail!("`{bin} {}` failed with {}", args.join(" "), output.status);
        }
        bail!("`{bin} {}` failed: {stderr}", args.join(" "));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\n', '\r'])
        .to_string())
}

/// Run a command and return stdout regardless of exit status — for tools that
/// use the exit code to mean "no results".
pub fn run_allow_failure(bin: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("running `{bin}` — is it installed?"))?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\n', '\r'])
        .to_string())
}

/// Run a command detached from this process, with no inherited stdio.
pub fn spawn(bin: &str, args: &[&str]) -> Result<Child> {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting `{bin}`"))
}

/// Expand a leading `~` and a leading `$HOME`.
pub fn expand(input: &str) -> PathBuf {    if input == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    }
    if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(input)
}

/// Is the process recorded in `path` still alive? Clears the file when it is not.
pub fn read_pid_alive(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(pid) = text.trim().parse::<i32>() else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    if !alive {
        let _ = std::fs::remove_file(path);
    }
    alive
}

/// `20261023-142233`, used for backups and history filenames.
pub fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil_from_unix(secs as i64);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// `2026-10-23 14:22`, for reading.
pub fn human_time() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, _) = civil_from_unix(secs as i64);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// Convert unix seconds to a UTC civil date (Howard Hinnant's algorithm).
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Largest single line accepted on a daemon or Hyprland socket by default.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Read one UTF-8 line without letting a peer grow the buffer without bound.
///
/// Returns `Ok(None)` at end of input, `Err(InvalidData)` when the line is
/// longer than `limit` bytes (including its newline) or is not valid UTF-8.
pub fn read_line_limited<R: BufRead>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<Option<String>> {
    let mut buffer = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buffer.is_empty() {
                return Ok(None);
            }
            break;
        }
        let take = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|position| position + 1)
            .unwrap_or(available.len());
        if buffer.len().saturating_add(take) > limit {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("line exceeds {limit} bytes"),
            ));
        }
        buffer.extend_from_slice(&available[..take]);
        reader.consume(take);
        if buffer.last() == Some(&b'\n') {
            break;
        }
    }
    String::from_utf8(buffer)
        .map(Some)
        .map_err(|_| Error::new(ErrorKind::InvalidData, "line is not valid UTF-8"))
}

/// Shorten for labels and notifications.
pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_sortable_and_fixed_width() {
        let stamp = timestamp();
        assert_eq!(stamp.len(), 15, "{stamp}");
        assert!(stamp.chars().nth(8) == Some('-'));
    }

    #[test]
    fn civil_dates_match_known_values() {
        // 2000-01-01T00:00:00Z
        assert_eq!(civil_from_unix(946_684_800), (2000, 1, 1, 0, 0, 0));
        // 1970-01-01T00:00:00Z
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        // 2026-10-23T13:45:07Z
        assert_eq!(civil_from_unix(1_792_763_107), (2026, 10, 23, 13, 45, 7));
    }

    #[test]
    fn which_finds_coreutils() {
        assert!(which("sh"));
        assert!(!which("definitely-not-a-real-binary-htlx"));
    }

    #[test]
    fn missing_tool_error_names_package() {
        let err = require_tool("htlx-definitely-absent", "some-package").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("some-package"), "{msg}");
        assert!(err.downcast_ref::<MissingTool>().is_some());
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("short", 10), "short");
        let long = truncate("héllo wörld", 5);
        assert_eq!(long.chars().count(), 5);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn limited_lines_accept_the_boundary_and_reject_oversized_input() {
        let mut reader = std::io::BufReader::with_capacity(3, &b"hello\nworld"[..]);
        assert_eq!(read_line_limited(&mut reader, 6).unwrap().as_deref(), Some("hello\n"));
        assert_eq!(read_line_limited(&mut reader, 5).unwrap().as_deref(), Some("world"));
        assert_eq!(read_line_limited(&mut reader, 5).unwrap(), None);

        let mut reader = std::io::BufReader::with_capacity(2, &b"hello\n"[..]);
        let err = read_line_limited(&mut reader, 5).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds 5"), "{err}");

        let mut reader = std::io::BufReader::new(&b"a\xffb\n"[..]);
        assert!(read_line_limited(&mut reader, 16).is_err());
    }
}
