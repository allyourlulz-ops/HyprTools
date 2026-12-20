//! Client side of the daemon socket.

use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::paths;
use crate::protocol::{Request, Response};
use crate::util;

/// Is a daemon listening right now?
pub fn is_running() -> bool {
    UnixStream::connect(paths::socket_path()).is_ok()
}

/// A reusable connection. Cheap enough that the CLI makes a new one per run;
/// the dashboard keeps one open for status polling.
#[derive(Debug)]
pub struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl Client {
    pub fn connect() -> Result<Self> {
        let path = paths::socket_path();
        let stream = UnixStream::connect(&path).with_context(|| {
            format!(
                "no daemon at {} — start it with `htlx daemon start` (or `htlx daemon enable` to start it with every login)",
                path.display()
            )
        })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .context("setting socket read timeout")?;
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .context("setting socket write timeout")?;
        let reader = BufReader::new(stream.try_clone().context("duplicating socket")?);
        Ok(Self {
            stream,
            reader,
            next_id: 1,
        })
    }

    pub fn call(&mut self, cmd: &str, args: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let request = Request {
            id: Some(id),
            cmd: cmd.to_string(),
            args,
        };
        self.stream
            .write_all(request.to_line()?.as_bytes())
            .with_context(|| format!("sending `{cmd}` to htlxd"))?;
        self.stream.flush().context("flushing daemon socket")?;

        let line = util::read_line_limited(&mut self.reader, util::MAX_LINE_BYTES)
            .with_context(|| format!("waiting for the reply to `{cmd}`"))?;
        let Some(line) = line else {
            bail!("htlxd closed the connection without replying to `{cmd}`");
        };
        let response: Response = serde_json::from_str(line.trim_end())
            .with_context(|| format!("decoding daemon reply: {}", line.trim_end()))?;
        response.into_result()
    }

    pub fn ping(&mut self) -> Result<()> {
        self.call("ping", Value::Null).map(|_| ())
    }
}

/// One-shot call.
pub fn call(cmd: &str, args: Value) -> Result<Value> {
    Client::connect()?.call(cmd, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_not_running_when_socket_is_absent() {
        // Point the runtime dir at an empty temporary directory.
        std::env::set_var("HTLX_RUNTIME_DIR", std::env::temp_dir().join("htlx-ipc-test"));
        assert!(!is_running());
        let err = Client::connect().unwrap_err().to_string();
        assert!(err.contains("htlx daemon start"), "{err}");
    }
}
