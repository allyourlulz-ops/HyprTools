//! Wire format between `htlx`/`htlx-settings` and `htlxd`.
//!
//! One JSON object per line over a unix stream socket. Requests carry an
//! optional id so a future multiplexed client can match replies; today every
//! client sends one request and reads one response.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<u64>,
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
}

impl Request {
    pub fn new(cmd: impl Into<String>) -> Self {
        Self {
            id: None,
            cmd: cmd.into(),
            args: Value::Object(serde_json::Map::new()),
        }
    }

    pub fn arg(mut self, key: &str, value: impl Into<Value>) -> Self {
        if !self.args.is_object() {
            self.args = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(map) = &mut self.args {
            map.insert(key.to_string(), value.into());
        }
        self
    }

    pub fn id(mut self, id: u64) -> Self {
        self.id = Some(id);
        self
    }

    pub fn to_line(&self) -> Result<String> {
        let mut line = serde_json::to_string(self)?;
        line.push('\n');
        Ok(line)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub id: Option<u64>,
    pub ok: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

impl Response {
    pub fn ok(id: Option<u64>, data: Value) -> Self {
        Self {
            id,
            ok: true,
            data,
            error: None,
        }
    }

    pub fn empty(id: Option<u64>) -> Self {
        Self::ok(id, Value::Null)
    }

    pub fn err(id: Option<u64>, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            data: Value::Null,
            error: Some(error.into()),
        }
    }

    pub fn to_line(&self) -> Result<String> {
        let mut line = serde_json::to_string(self)?;
        line.push('\n');
        Ok(line)
    }

    pub fn into_result(self) -> Result<Value> {
        if self.ok {
            Ok(self.data)
        } else {
            bail!(
                "{}",
                self.error.unwrap_or_else(|| "daemon reported failure".into())
            )
        }
    }
}

/// Field of a `status` reply, with a typed accessor so callers do not juggle
/// `serde_json::Value` by hand.
pub fn field<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    data.get(key)
}

pub fn as_bool(value: Option<&Value>) -> bool {
    value.and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn as_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(|v| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_serialises_to_one_line() {
        let req = Request::new("awake.on").arg("minutes", 30).id(7);
        let line = req.to_line().unwrap();
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        assert!(line.contains("\"minutes\":30"));
    }

    #[test]
    fn error_response_becomes_err() {
        let response = Response::err(Some(1), "no focused window");
        let err = response.into_result().unwrap_err();
        assert_eq!(err.to_string(), "no focused window");
    }

    #[test]
    fn ok_response_round_trips_data() {
        let response = Response::ok(None, serde_json::json!({"pinned": ["0x1"]}));
        let data = response.into_result().unwrap();
        assert_eq!(data["pinned"][0], "0x1");
    }

    #[test]
    fn empty_args_deserialise_when_omitted() {
        let req: Request = serde_json::from_str(r#"{"cmd":"ping"}"#).unwrap();
        assert_eq!(req.cmd, "ping");
        assert!(req.args.is_null());
    }
}
