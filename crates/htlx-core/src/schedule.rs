//! Awake schedules: time-of-day windows saved in the Awake options.
//!
//! A schedule is a name, the days it runs on, and a start and end time. It is
//! active from its start time up to (not including) its end time; a window that
//! ends earlier than it starts runs past midnight into the next day.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;

/// One entry of `[modules.awake.options.schedules]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub name: String,
    /// Weekdays it starts on, Monday = 1 … Sunday = 7, sorted.
    pub days: Vec<u8>,
    /// Minutes from midnight when the window starts.
    pub start: u16,
    /// Minutes from midnight when the window ends.
    pub end: u16,
}

impl Schedule {
    /// Is this schedule running at `weekday` (Monday = 1) and `minute` minutes
    /// from midnight?
    pub fn active(&self, weekday: u8, minute: u16) -> bool {
        let weekday = weekday.clamp(1, 7);
        if self.start < self.end {
            self.days.contains(&weekday) && minute >= self.start && minute < self.end
        } else if minute >= self.start {
            self.days.contains(&weekday)
        } else if minute < self.end {
            // The tail of yesterday's window.
            let yesterday = if weekday == 1 { 7 } else { weekday - 1 };
            self.days.contains(&yesterday)
        } else {
            false
        }
    }
}

/// A day name or three-letter abbreviation, Monday = 1 … Sunday = 7.
pub fn parse_day(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" => Some(1),
        "tue" | "tues" | "tuesday" => Some(2),
        "wed" | "weds" | "wednesday" => Some(3),
        "thu" | "thur" | "thurs" | "thursday" => Some(4),
        "fri" | "friday" => Some(5),
        "sat" | "saturday" => Some(6),
        "sun" | "sunday" => Some(7),
        _ => None,
    }
}

/// A 24-hour `HH:MM` time, as minutes from midnight.
pub fn parse_time(text: &str) -> Option<u16> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let hours: u16 = hours.parse().ok()?;
    let minutes: u16 = minutes.parse().ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(hours * 60 + minutes)
}

/// The schedules saved in the Awake options.
///
/// An entry that is not a table, has no name, days or valid times, or has the
/// same start and end time is skipped with a note rather than making the rest
/// unusable.
pub fn schedules(config: &Config) -> Vec<Schedule> {
    let module = config.module("awake");
    let Some(values) = module
        .options
        .get("schedules")
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    let mut saved = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let number = index + 1;
        let Some(table) = value.as_table() else {
            eprintln!("awake: schedule {number} is not a table; skipped");
            continue;
        };
        let text = |key: &str| {
            table
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let Some(name) = text("name") else {
            eprintln!("awake: schedule {number} needs a name; skipped");
            continue;
        };
        let Some(days) = table.get("days").and_then(|value| value.as_array()) else {
            eprintln!("awake: schedule {name} needs a days list; skipped");
            continue;
        };
        let mut weekdays: Vec<u8> = Vec::new();
        let mut unknown_day = false;
        for day in days {
            match day.as_str().and_then(parse_day) {
                Some(day) => {
                    if !weekdays.contains(&day) {
                        weekdays.push(day);
                    }
                }
                None => unknown_day = true,
            }
        }
        if unknown_day {
            eprintln!("awake: schedule {name} has an unknown day; skipped");
            continue;
        }
        if weekdays.is_empty() {
            eprintln!("awake: schedule {name} has no days; skipped");
            continue;
        }
        weekdays.sort();
        let (Some(start), Some(end)) = (
            text("start").and_then(|value| parse_time(&value)),
            text("end").and_then(|value| parse_time(&value)),
        ) else {
            eprintln!("awake: schedule {name} needs start and end times as HH:MM; skipped");
            continue;
        };
        if start == end {
            eprintln!("awake: schedule {name} has the same start and end time; skipped");
            continue;
        }
        saved.push(Schedule {
            name,
            days: weekdays,
            start,
            end,
        });
    }
    saved
}

/// The names of the schedules running at `weekday` and `minute`, in the order
/// they were saved.
pub fn active_names(schedules: &[Schedule], weekday: u8, minute: u16) -> Vec<String> {
    schedules
        .iter()
        .filter(|schedule| schedule.active(weekday, minute))
        .map(|schedule| schedule.name.clone())
        .collect()
}

/// The local weekday (Monday = 1 … Sunday = 7) and minutes since midnight.
pub fn local_now() -> (u8, u16) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r fills our own `tm` from our own `secs`.
    if unsafe { !libc::localtime_r(&secs, &mut tm).is_null() } {
        let weekday = match tm.tm_wday {
            0 => 7,
            other => other as u8,
        };
        return (weekday, (tm.tm_hour as u16) * 60 + tm.tm_min as u16);
    }
    // localtime_r failed: fall back to UTC rather than losing the schedule.
    let (_, _, _, hours, minutes, _) = crate::util::civil_from_unix(secs as i64);
    let days = (secs as i64).div_euclid(86_400);
    let weekday = ((days + 3).rem_euclid(7) + 1) as u8;
    (weekday, (hours as u16) * 60 + minutes as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(name: &str, days: &[u8], start: (u16, u16), end: (u16, u16)) -> Schedule {
        Schedule {
            name: name.to_string(),
            days: days.to_vec(),
            start: start.0 * 60 + start.1,
            end: end.0 * 60 + end.1,
        }
    }

    fn config_with(entries: &str) -> Config {
        let table: toml::Table = toml::from_str(entries).unwrap();
        let mut config = Config::with_defaults();
        config.set_option(
            "awake",
            "schedules",
            toml::Value::Array(
                table
                    .get("schedules")
                    .and_then(|value| value.as_array())
                    .cloned()
                    .unwrap_or_default(),
            ),
        );
        config
    }

    #[test]
    fn days_and_times_parse() {
        assert_eq!(parse_day("Mon"), Some(1));
        assert_eq!(parse_day("tuesday"), Some(2));
        assert_eq!(parse_day("THURS"), Some(4));
        assert_eq!(parse_day("sunday"), Some(7));
        assert_eq!(parse_day("funday"), None);
        assert_eq!(parse_time("09:05"), Some(9 * 60 + 5));
        assert_eq!(parse_time("23:59"), Some(23 * 60 + 59));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("9:60"), None);
        assert_eq!(parse_time("noon"), None);
    }

    #[test]
    fn a_schedule_is_active_from_start_up_to_its_end() {
        let work = schedule("Work", &[1, 2, 3, 4, 5], (9, 0), (17, 0));
        assert!(!work.active(1, 8 * 60 + 59));
        assert!(work.active(1, 9 * 60));
        assert!(work.active(1, 12 * 60));
        assert!(work.active(1, 16 * 60 + 59));
        assert!(!work.active(1, 17 * 60), "the end time is not included");
        assert!(!work.active(6, 12 * 60), "Saturday is not in its days");
    }

    #[test]
    fn a_window_ending_before_it_starts_runs_past_midnight() {
        let night = schedule("Night", &[1, 2], (22, 0), (6, 0));
        assert!(!night.active(1, 21 * 60 + 59));
        assert!(night.active(1, 22 * 60));
        assert!(night.active(1, 23 * 60 + 59));
        // The early hours of Tuesday belong to Monday's window.
        assert!(night.active(2, 2 * 60));
        assert!(!night.active(2, 6 * 60));
        assert!(!night.active(2, 12 * 60));
        // Wednesday morning is the tail of Tuesday's window…
        assert!(night.active(3, 2 * 60));
        // …and Thursday morning has no window before it, so it is off.
        assert!(!night.active(4, 2 * 60));
    }

    #[test]
    fn schedules_are_read_from_the_awake_options() {
        let config = config_with(
            r#"
            [[schedules]]
            name = "Work"
            days = ["mon", "tue", "wed", "thu", "fri"]
            start = "09:00"
            end = "17:30"

            [[schedules]]
            name = "Night"
            days = ["sun"]
            start = "22:00"
            end = "06:00"
            "#,
        );
        let saved = schedules(&config);
        assert_eq!(saved.len(), 2, "{saved:?}");
        assert_eq!(saved[0].name, "Work");
        assert_eq!(saved[0].days, vec![1, 2, 3, 4, 5]);
        assert_eq!(saved[0].start, 9 * 60);
        assert_eq!(saved[0].end, 17 * 60 + 30);
        assert_eq!(saved[1].name, "Night");
        assert_eq!(saved[1].days, vec![7]);
        assert!(schedules(&Config::with_defaults()).is_empty());
    }

    #[test]
    fn a_broken_schedule_is_skipped_without_losing_the_others() {
        let config = config_with(
            r#"
            [[schedules]]
            days = ["mon"]
            start = "09:00"
            end = "17:00"

            [[schedules]]
            name = "Bad day"
            days = ["funday"]
            start = "09:00"
            end = "17:00"

            [[schedules]]
            name = "Bad time"
            days = ["mon"]
            start = "25:00"
            end = "17:00"

            [[schedules]]
            name = "Empty"
            days = []
            start = "09:00"
            end = "17:00"

            [[schedules]]
            name = "Same"
            days = ["mon"]
            start = "09:00"
            end = "09:00"

            [[schedules]]
            name = "Good"
            days = ["wed", "wed"]
            start = "8:00"
            end = "12:00"
            "#,
        );
        let saved = schedules(&config);
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(saved[0].name, "Good");
        assert_eq!(saved[0].days, vec![3]);
    }

    #[test]
    fn overlapping_schedules_are_all_active_until_each_ends() {
        let saved = vec![
            schedule("Work", &[1], (9, 0), (17, 0)),
            schedule("Lunch", &[1], (12, 0), (13, 0)),
            schedule("Evening", &[1], (16, 0), (18, 0)),
        ];
        assert_eq!(active_names(&saved, 1, 10 * 60), ["Work"]);
        assert_eq!(active_names(&saved, 1, 12 * 60 + 30), ["Work", "Lunch"]);
        assert_eq!(active_names(&saved, 1, 16 * 60 + 30), ["Work", "Evening"]);
        assert_eq!(active_names(&saved, 1, 17 * 60), ["Evening"]);
        assert_eq!(active_names(&saved, 1, 18 * 60), Vec::<String>::new());
        assert!(active_names(&saved, 2, 12 * 60).is_empty());
    }

    #[test]
    fn local_now_is_a_valid_weekday_and_time() {
        let (weekday, minute) = local_now();
        assert!((1..=7).contains(&weekday), "{weekday}");
        assert!(minute < 24 * 60, "{minute}");
    }
}
