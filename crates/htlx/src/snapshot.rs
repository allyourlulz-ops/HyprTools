//! The status snapshot behind `htlx status --json` and `htlx status --waybar`.
//!
//! Both outputs come from the same two inputs: how many utilities the
//! configuration file enables, and the daemon's `status` reply — which is absent
//! when the daemon is not running, so nothing is awake and nothing is pinned.

use serde_json::{json, Value};

pub struct Snapshot {
    /// `off`, `timed`, `indefinite`, `lid`, or `on` when the daemon did not
    /// say which mode it is in.
    pub awake: String,
    /// Minutes left while Awake runs on a timer; `None` otherwise.
    pub remaining_minutes: Option<u64>,
    pub pinned_windows: usize,
    pub enabled_modules: usize,
}

impl Snapshot {
    /// Read the daemon's `status` reply (`None` when it did not answer) and
    /// the number of enabled utilities from the configuration.
    pub fn new(daemon: Option<&Value>, enabled_modules: usize) -> Self {
        let awake = daemon.and_then(|status| status.get("awake"));
        let on = awake
            .and_then(|awake| awake.get("awake"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mode = awake
            .and_then(|awake| awake.get("mode"))
            .and_then(Value::as_str);
        let remaining_seconds = awake
            .and_then(|awake| awake.get("remaining_seconds"))
            .and_then(Value::as_u64);
        let pinned_windows = daemon
            .and_then(|status| status.get("pinned_count"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;

        Self {
            awake: if on {
                mode.unwrap_or("on").to_string()
            } else {
                "off".to_string()
            },
            // A part of a minute is still a minute: "1m left" is honest where
            // "0m left" would read as already off.
            remaining_minutes: remaining_seconds.map(|seconds| seconds.div_ceil(60)),
            pinned_windows,
            enabled_modules,
        }
    }

    /// `htlx status --json`: one compact object for scripts.
    pub fn compact(&self) -> Value {
        json!({
            "awake": self.awake,
            "remaining_minutes": self.remaining_minutes,
            "pinned_windows": self.pinned_windows,
            "enabled_modules": self.enabled_modules,
        })
    }

    /// `htlx status --waybar`: the object a Waybar `custom` module reads.
    ///
    /// Nothing awake and no window pinned is an empty `text`, which the
    /// `hide-empty-text` option in the Waybar config turns into a hidden
    /// module.
    pub fn waybar(&self) -> Value {
        let awake = self.awake != "off";
        let pinned = self.pinned_windows > 0;
        if !awake && !pinned {
            return json!({
                "text": "",
                "tooltip": "",
                "class": "idle",
            });
        }

        let mut text = Vec::new();
        let mut tooltip = Vec::new();
        if awake {
            text.push(self.awake_text());
            tooltip.push(self.awake_tooltip());
        }
        if pinned {
            text.push(format!("{} pinned", self.pinned_windows));
            tooltip.push(format!(
                "{} window{} pinned on top",
                self.pinned_windows,
                if self.pinned_windows == 1 { "" } else { "s" }
            ));
        }

        json!({
            "text": text.join(" · "),
            // Waybar splits a multiline tooltip on a carriage return, not a
            // newline (waybar-custom(5)).
            "tooltip": tooltip.join("\r"),
            "class": if awake { "awake" } else { "pinned" },
        })
    }

    fn awake_text(&self) -> String {
        match self.awake.as_str() {
            "timed" => match self.remaining_minutes {
                Some(minutes) => format!("awake {minutes}m"),
                None => "awake".to_string(),
            },
            "lid" => "awake (lid)".to_string(),
            _ => "awake".to_string(),
        }
    }

    fn awake_tooltip(&self) -> String {
        match self.awake.as_str() {
            "timed" => match self.remaining_minutes {
                Some(1) => "Awake for 1 more minute".to_string(),
                Some(minutes) => format!("Awake for {minutes} more minutes"),
                None => "Awake until turned off".to_string(),
            },
            "lid" => "Awake, even with the lid closed".to_string(),
            _ => "Awake until turned off".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(pinned: u64, awake: bool, mode: Option<&str>, seconds: Option<u64>) -> Value {
        let mut value = json!({
            "pinned_count": pinned,
            "awake": { "awake": awake, "mode": mode },
        });
        if let Some(seconds) = seconds {
            value["awake"]["remaining_seconds"] = json!(seconds);
        }
        value
    }

    #[test]
    fn compact_has_exactly_the_four_fields_a_script_needs() {
        let snapshot = Snapshot::new(None, 4);
        let compact = snapshot.compact();
        let mut keys: Vec<&str> = compact
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            ["awake", "enabled_modules", "pinned_windows", "remaining_minutes"]
        );
        assert_eq!(compact["awake"], "off");
        assert!(compact["remaining_minutes"].is_null());
        assert_eq!(compact["pinned_windows"], 0);
        assert_eq!(compact["enabled_modules"], 4);
    }

    #[test]
    fn nothing_active_prints_an_empty_text_so_waybar_hides_the_module() {
        let from_daemon = Snapshot::new(Some(&reply(0, false, None, None)), 4);
        assert_eq!(from_daemon.waybar()["text"], "");
        assert_eq!(from_daemon.waybar()["tooltip"], "");
        assert_eq!(from_daemon.waybar()["class"], "idle");

        let without_daemon = Snapshot::new(None, 4);
        assert_eq!(without_daemon.waybar()["text"], "");
    }

    #[test]
    fn a_timed_awake_reports_minutes_left_rounded_up() {
        let snapshot = Snapshot::new(Some(&reply(0, true, Some("timed"), Some(720))), 4);
        assert_eq!(snapshot.compact()["awake"], "timed");
        assert_eq!(snapshot.compact()["remaining_minutes"], 12);
        assert_eq!(snapshot.waybar()["text"], "awake 12m");
        assert_eq!(snapshot.waybar()["tooltip"], "Awake for 12 more minutes");
        assert_eq!(snapshot.waybar()["class"], "awake");

        // The last few seconds are still a minute rather than none.
        let ending = Snapshot::new(Some(&reply(0, true, Some("timed"), Some(5))), 4);
        assert_eq!(ending.compact()["remaining_minutes"], 1);
        assert_eq!(ending.waybar()["tooltip"], "Awake for 1 more minute");
    }

    #[test]
    fn indefinite_and_lid_awake_show_no_remaining_minutes() {
        let indefinite = Snapshot::new(Some(&reply(0, true, Some("indefinite"), None)), 4);
        assert_eq!(indefinite.compact()["awake"], "indefinite");
        assert!(indefinite.compact()["remaining_minutes"].is_null());
        assert_eq!(indefinite.waybar()["text"], "awake");
        assert_eq!(indefinite.waybar()["tooltip"], "Awake until turned off");

        let lid = Snapshot::new(Some(&reply(0, true, Some("lid"), None)), 4);
        assert_eq!(lid.waybar()["text"], "awake (lid)");
        assert_eq!(lid.waybar()["tooltip"], "Awake, even with the lid closed");
        assert_eq!(lid.waybar()["class"], "awake");
    }

    #[test]
    fn pinned_windows_show_when_awake_is_off() {
        let snapshot = Snapshot::new(Some(&reply(3, false, None, None)), 4);
        assert_eq!(snapshot.compact()["pinned_windows"], 3);
        assert_eq!(snapshot.waybar()["text"], "3 pinned");
        assert_eq!(snapshot.waybar()["tooltip"], "3 windows pinned on top");
        assert_eq!(snapshot.waybar()["class"], "pinned");

        let one = Snapshot::new(Some(&reply(1, false, None, None)), 4);
        assert_eq!(one.waybar()["text"], "1 pinned");
        assert_eq!(one.waybar()["tooltip"], "1 window pinned on top");
    }

    #[test]
    fn awake_and_pinned_are_both_shown() {
        let snapshot = Snapshot::new(Some(&reply(2, true, Some("timed"), Some(120))), 4);
        let waybar = snapshot.waybar();
        assert_eq!(waybar["text"], "awake 2m · 2 pinned");
        assert_eq!(
            waybar["tooltip"],
            "Awake for 2 more minutes\r2 windows pinned on top"
        );
        assert_eq!(waybar["class"], "awake");
    }

    #[test]
    fn an_awake_reply_without_a_mode_still_counts_as_awake() {
        let snapshot = Snapshot::new(Some(&json!({"awake": {"awake": true}})), 4);
        assert_eq!(snapshot.compact()["awake"], "on");
        assert_eq!(snapshot.waybar()["text"], "awake");
    }

    #[test]
    fn the_waybar_object_is_one_line_of_json() {
        let snapshot = Snapshot::new(Some(&reply(1, true, Some("timed"), Some(90))), 4);
        let line = serde_json::to_string(&snapshot.waybar()).unwrap();
        assert!(!line.contains('\n'), "{line}");
        let parsed: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["class"], "awake");
        assert!(parsed.get("text").is_some());
        assert!(parsed.get("tooltip").is_some());
    }
}
