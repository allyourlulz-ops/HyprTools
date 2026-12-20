//! The Hyprland event socket.
//!
//! Events arrive as `name>>data` lines. We keep a blocking reader and let the
//! daemon route events to whichever subsystem cares about them.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use htlx_core::util;

use crate::client::Hypr;

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub name: String,
    pub data: String,
}

impl Event {
    /// Window address carried by `activewindowv2`, `openwindow`, `closewindow`.
    pub fn address(&self) -> Option<&str> {
        match self.name.as_str() {
            "activewindowv2" => Some(self.data.trim()),
            "openwindow" | "closewindow" | "movewindowv2" => {
                self.data.split(',').next().map(str::trim)
            }
            _ => None,
        }
    }
}

pub fn parse_line(line: &str) -> Option<Event> {
    let (name, data) = line.split_once(">>")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some(Event {
        name: name.to_string(),
        data: data.trim_end_matches(['\n', '\r']).to_string(),
    })
}

pub struct EventStream {
    reader: BufReader<UnixStream>,
}

impl EventStream {
    /// The event socket lives beside the command socket.
    pub fn connect(hypr: &Hypr) -> Result<Self> {
        Self::connect_path(hypr.events_path())
    }

    pub fn connect_path(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .with_context(|| format!("connecting to the Hyprland event socket {}", path.display()))?;
        // No read timeout: this blocks until Hyprland speaks, which is the
        // whole point. The daemon stops the thread by closing the process.
        stream
            .set_read_timeout(None)
            .context("clearing the event socket timeout")?;
        let _ = stream.set_nonblocking(false);
        Ok(Self {
            reader: BufReader::new(stream),
        })
    }

    pub fn set_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.reader
            .get_ref()
            .set_read_timeout(timeout)
            .context("setting event socket timeout")
    }

    /// Block for the next event. `None` means the socket closed.
    pub fn next_event(&mut self) -> Option<Event> {
        loop {
            match util::read_line_limited(&mut self.reader, util::MAX_LINE_BYTES) {
                Ok(Some(line)) => {
                    if let Some(event) = parse_line(&line) {
                        return Some(event);
                    }
                    // Blank line or an unknown shape: keep reading.
                }
                Ok(None) => return None,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
    }

    /// Events until one matches, for one-shot waits.
    pub fn wait_for<F: Fn(&Event) -> bool>(&mut self, predicate: F) -> Option<Event> {
        std::iter::from_fn(|| self.next_event()).find(|event| predicate(event))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_active_window_event() {
        let event = parse_line("activewindowv2>>0x55d0a1b2\n").unwrap();
        assert_eq!(event.name, "activewindowv2");
        assert_eq!(event.address(), Some("0x55d0a1b2"));
    }

    #[test]
    fn parses_open_window_payload() {
        let event = parse_line("openwindow>>1a2b,3,kitty,~/src").unwrap();
        assert_eq!(event.address(), Some("1a2b"));
    }

    #[test]
    fn ignores_malformed_lines() {
        assert!(parse_line("no separator").is_none());
        assert!(parse_line(">>orphan").is_none());
    }

    #[test]
    fn keeps_commas_inside_data() {
        let event = parse_line("openwindow>>aa,1,kitty,title, with, commas").unwrap();
        assert_eq!(event.data, "aa,1,kitty,title, with, commas");
    }
}
