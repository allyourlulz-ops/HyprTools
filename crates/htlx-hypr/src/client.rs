//! The Hyprland command socket.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::windows::{Monitor, Window};

const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// A handle to one Hyprland instance.
#[derive(Debug, Clone)]
pub struct Hypr {
    socket: PathBuf,
    events: PathBuf,
}

impl Hypr {
    /// Locate the sockets of the running instance.
    pub fn connect() -> Result<Self> {
        if let Some(explicit) = std::env::var_os("HTLX_HYPR_SOCKET") {
            let socket = PathBuf::from(explicit);
            let events = socket.with_file_name(".socket2.sock");
            if socket.exists() {
                return Ok(Self { socket, events });
            }
            bail!(
                "HTLX_HYPR_SOCKET points at {}, which does not exist",
                socket.display()
            );
        }

        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").context(
            "HYPRLAND_INSTANCE_SIGNATURE is not set, so this is not a Hyprland session; \
             HTLX's window features need Hyprland",
        )?;

        let mut roots = Vec::new();
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            roots.push(PathBuf::from(runtime).join("hypr"));
        }
        roots.push(PathBuf::from("/tmp/hypr"));

        for root in roots {
            let dir = root.join(&signature);
            let socket = dir.join(".socket.sock");
            if socket.exists() {
                return Ok(Self {
                    socket,
                    events: dir.join(".socket2.sock"),
                });
            }
        }

        bail!(
            "Hyprland instance {signature} has no command socket; tried \
             $XDG_RUNTIME_DIR/hypr and /tmp/hypr"
        )
    }

    pub fn socket_path(&self) -> &PathBuf {
        &self.socket
    }

    pub fn events_path(&self) -> &PathBuf {
        &self.events
    }

    /// Send a raw command and return the reply.
    pub fn cmd(&self, command: &str) -> Result<String> {
        let mut stream = UnixStream::connect(&self.socket).with_context(|| {
            format!("connecting to the Hyprland socket {}", self.socket.display())
        })?;
        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .context("setting Hyprland read timeout")?;
        stream
            .write_all(command.as_bytes())
            .with_context(|| format!("sending `{command}` to Hyprland"))?;
        stream
            .shutdown(Shutdown::Write)
            .context("closing the Hyprland command stream")?;
        let mut reply = String::new();
        let limit = 8 * 1024 * 1024u64;
        let mut limited = stream.take(limit + 1);
        limited
            .read_to_string(&mut reply)
            .with_context(|| format!("reading Hyprland's reply to `{command}`"))?;
        if reply.len() as u64 > limit {
            bail!("Hyprland's reply to `{command}` is too large");
        }
        Ok(reply.trim_end_matches(['\n', '\r']).to_string())
    }

    /// `j/<command>` — ask Hyprland for JSON.
    pub fn json(&self, command: &str) -> Result<Value> {
        let raw = self.cmd(&format!("j/{command}"))?;
        if raw.is_empty() {
            bail!("Hyprland returned nothing for `j/{command}`");
        }
        serde_json::from_str(&raw)
            .with_context(|| format!("Hyprland's `j/{command}` reply is not JSON: {raw}"))
    }

    /// Like [`Hypr::json`] but yields `Null` instead of failing, for the many
    /// queries that legitimately return nothing (no active window, no binds).
    pub fn json_or_null(&self, command: &str) -> Value {
        match self.cmd(&format!("j/{command}")) {
            Ok(raw) if !raw.is_empty() => serde_json::from_str(&raw).unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }

    pub fn dispatch(&self, dispatcher: &str) -> Result<String> {
        self.cmd(&format!("dispatch {dispatcher}"))
    }

    pub fn keyword(&self, keyword: &str, value: &str) -> Result<String> {
        self.cmd(&format!("keyword {keyword} {value}"))
    }

    pub fn reload(&self) -> Result<()> {
        self.cmd("reload").map(|_| ())
    }

    /// The focused window, if there is one.
    pub fn active_window(&self) -> Result<Option<Window>> {
        let value = self.json_or_null("activewindow");
        if value.is_null() || value.as_object().map(|o| o.is_empty()).unwrap_or(true) {
            return Ok(None);
        }
        Ok(serde_json::from_value(value).ok())
    }

    pub fn clients(&self) -> Result<Vec<Window>> {
        match self.json("clients") {
            Ok(Value::Array(items)) => Ok(items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect()),
            Ok(_) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    pub fn window(&self, address: &str) -> Result<Option<Window>> {
        Ok(self
            .clients()?
            .into_iter()
            .find(|w| addresses_equal(&w.address, address)))
    }

    pub fn monitors(&self) -> Result<Vec<Monitor>> {
        match self.json("monitors") {
            Ok(Value::Array(items)) => Ok(items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .filter(|m: &Monitor| !m.disabled)
                .collect()),
            Ok(_) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    /// The monitor that has focus, which is also where Hyprland will place a
    /// new fullscreen window.
    pub fn focused_monitor(&self) -> Result<Monitor> {
        let monitors = self.monitors()?;
        monitors
            .iter()
            .find(|m| m.focused)
            .or_else(|| monitors.first())
            .cloned()
            .context("Hyprland reports no active monitor")
    }

    pub fn monitor_named(&self, name: &str) -> Result<Option<Monitor>> {
        Ok(self.monitors()?.into_iter().find(|m| m.name == name))
    }

    /// Cursor position in the compositor's logical coordinate space.
    pub fn cursor_pos(&self) -> Result<(f64, f64)> {
        let raw = self.cmd("cursorpos")?;
        let (x, y) = raw
            .split_once(',')
            .with_context(|| format!("unexpected cursorpos reply: {raw}"))?;
        Ok((
            x.trim().parse::<f64>().context("cursorpos x")?,
            y.trim().parse::<f64>().context("cursorpos y")?,
        ))
    }

    pub fn binds(&self) -> Result<Vec<crate::binds::HyprBind>> {
        match self.json("binds") {
            Ok(Value::Array(items)) => Ok(items
                .into_iter()
                .filter_map(|item| serde_json::from_value(item).ok())
                .collect()),
            Ok(_) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    /// `(major, minor)` of the running compositor, when it can be parsed.
    pub fn version(&self) -> Option<(u32, u32)> {
        let raw = self.cmd("version").ok()?;
        parse_version(&raw)
    }

    /// Desktop notification through Hyprland's own notifier.
    pub fn notify(&self, icon: i32, millis: i32, colour: &str, message: &str) {
        let message = message.replace('\n', " ");
        let _ = self.cmd(&format!("notify {icon} {millis} {colour} {message}"));
    }

    pub fn notify_ok(&self, message: &str) {
        self.notify(1, 2500, "rgb(88cc88)", message);
    }

    pub fn notify_error(&self, message: &str) {
        self.notify(3, 4000, "rgb(cc5555)", message);
    }
}

/// Hyprland prints addresses as `0x...`; be forgiving about case and prefix.
pub fn addresses_equal(a: &str, b: &str) -> bool {
    normalize_address(a) == normalize_address(b)
}

pub fn normalize_address(address: &str) -> String {
    let lower = address.trim().to_ascii_lowercase();
    match lower.strip_prefix("0x") {
        Some(rest) => format!("0x{rest}"),
        None => format!("0x{lower}"),
    }
}

fn parse_version(raw: &str) -> Option<(u32, u32)> {
    // "Hyprland 0.41.2 built from branch ..." or "Hyprland, built from branch ... at commit ... (0.45.0)"
    let token = raw
        .split_whitespace()
        .find(|word| {
            let mut parts = word.split('.');
            matches!((parts.next(), parts.next()), (Some(a), Some(b))
                if a.chars().all(|c| c.is_ascii_digit()) && !a.is_empty()
                    && b.chars().all(|c| c.is_ascii_digit()) && !b.is_empty())
        })
        .or_else(|| {
            // Fall back to a parenthesised version anywhere in the string.
            let start = raw.find('(')?;
            let end = raw[start..].find(')')? + start;
            raw[start + 1..end].split('.').next().map(|_| &raw[start + 1..end])
        })?;
    let mut parts = token.split('.');
    let major = parts.next()?.trim().parse().ok()?;
    let minor = parts.next()?.trim().parse().ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_compare_without_prefix_noise() {
        assert!(addresses_equal("0x55AABB", "0x55aabb"));
        assert!(addresses_equal("55aabb", "0x55AABB"));
        assert!(!addresses_equal("0x1", "0x2"));
    }

    #[test]
    fn version_parsing_handles_both_shapes() {
        assert_eq!(
            parse_version("Hyprland 0.41.2 built from branch main"),
            Some((0, 41))
        );
        assert_eq!(
            parse_version("Hyprland, built from branch main at commit abc (0.45.0)"),
            Some((0, 45))
        );
        assert_eq!(parse_version("no version here"), None);
    }

    #[test]
    fn bogus_instance_signature_is_an_error_naming_hyprland() {
        std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", "htlx-test-does-not-exist");
        let err = Hypr::connect().unwrap_err().to_string();
        assert!(err.contains("htlx-test-does-not-exist"), "{err}");
        std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE");
    }
}
