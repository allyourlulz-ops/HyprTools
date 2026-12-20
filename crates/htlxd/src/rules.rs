//! Window rules for FancyZones.
//!
//! A rule is one table in `[[modules.fancy-zones.options.rules]]`:
//!
//! ```toml
//! [[modules.fancy-zones.options.rules]]
//! class = "firefox"   # or `title`: a plain substring of the window
//! zone = 2            # 1-based, as `htlx fancy-zones send 2` counts
//! layout = "coding"   # optional: the monitor's own layout otherwise
//! ```
//!
//! The daemon watches Hyprland's `openwindow` events, takes the first rule
//! that matches the window's class or title, and once the window is mapped
//! hands it to `htlx fancy-zones place`, which works out the same zone
//! geometry the `send` action uses. A window no rule matches is left where
//! Hyprland put it.

use std::sync::Arc;
use std::time::Duration;

use htlx_hypr::Event;

use crate::state::Shared;

/// How long to wait for a new window to be mapped, and how often to look.
const MAPPED_WAIT: Duration = Duration::from_millis(50);
const MAPPED_STEPS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Plain substring of the window's class, when the rule matches on it.
    pub class: Option<String>,
    /// Plain substring of the window's title, when the rule matches on it.
    pub title: Option<String>,
    /// Zone number, 1-based.
    pub zone: usize,
    /// Layout id to place in; the monitor's layout when absent.
    pub layout: Option<String>,
}

/// Read the rules out of the fancy-zones options.
///
/// A rule without a zone, or with nothing to match, is skipped with a note so
/// one bad rule does not stop the rest.
pub fn parse(options: &toml::Table) -> Vec<Rule> {
    let Some(values) = options.get("rules").and_then(|value| value.as_array()) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let number = index + 1;
        let Some(table) = value.as_table() else {
            eprintln!("fancy-zones: rule {number} is not a table; skipped");
            continue;
        };
        let text = |key: &str| {
            table
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let class = text("class");
        let title = text("title");
        if class.is_none() && title.is_none() {
            eprintln!("fancy-zones: rule {number} names neither a class nor a title; skipped");
            continue;
        }
        let zone = match table.get("zone").and_then(|value| value.as_integer()) {
            Some(zone) if zone >= 1 => zone as usize,
            _ => {
                eprintln!("fancy-zones: rule {number} has no zone number; skipped");
                continue;
            }
        };
        rules.push(Rule {
            class,
            title,
            zone,
            layout: text("layout"),
        });
    }
    rules
}

/// A plain substring, ignoring case: `firefox` matches `Firefox` and
/// `firefox-esr`.
fn contains(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn matches(rule: &Rule, class: &str, title: &str) -> bool {
    rule.class
        .as_deref()
        .map(|needle| contains(class, needle))
        .unwrap_or(false)
        || rule
            .title
            .as_deref()
            .map(|needle| contains(title, needle))
            .unwrap_or(false)
}

/// The first rule, in the order they are written, that matches a window.
pub fn first_match<'a>(rules: &'a [Rule], class: &str, title: &str) -> Option<&'a Rule> {
    rules.iter().find(|rule| matches(rule, class, title))
}

/// The parts of an `openwindow` payload that matter:
/// `ADDRESS,WORKSPACENAME,CLASS,TITLE`. The title keeps its own commas.
pub fn parse_open(data: &str) -> Option<(&str, &str, &str)> {
    let mut parts = data.splitn(4, ',');
    let address = parts.next()?.trim();
    let _workspace = parts.next()?;
    let class = parts.next()?.trim();
    let title = parts.next().unwrap_or("").trim();
    if address.is_empty() {
        return None;
    }
    Some((address, class, title))
}

/// Hyprland events the rules care about: a window opening.
pub fn on_event(shared: &Arc<Shared>, event: &Event) {
    if event.name != "openwindow" {
        return;
    }
    let config = shared.config();
    if !config.enabled("fancy-zones") {
        return;
    }
    let rules = parse(&config.module("fancy-zones").options);
    if rules.is_empty() {
        return;
    }
    let Some((address, class, title)) = parse_open(&event.data) else {
        return;
    };
    let Some(rule) = first_match(&rules, class, title) else {
        return;
    };
    let address = address.to_string();
    let zone = rule.zone;
    let layout = rule.layout.clone();
    let shared = shared.clone();
    // Waiting for the window to map belongs off the event loop: the next
    // Hyprland event must not be held up by one window's placement.
    std::thread::spawn(move || place(&shared, &address, zone, layout.as_deref()));
}

/// Wait for a window to be mapped, then place it in the rule's zone. The
/// geometry is `send`'s, so the placing runs in `htlx fancy-zones place`,
/// where the zone maths lives.
fn place(shared: &Shared, address: &str, zone: usize, layout: Option<&str>) {
    let Some(hypr) = shared.hypr.as_ref() else {
        return;
    };
    let mut mapped = false;
    for _ in 0..MAPPED_STEPS {
        match hypr.window(address) {
            Ok(Some(window)) if window.mapped => {
                mapped = true;
                break;
            }
            Ok(Some(_)) => std::thread::sleep(MAPPED_WAIT),
            // Gone again before it was placed: there is nothing to place.
            Ok(None) => return,
            Err(_) => return,
        }
    }
    if !mapped {
        eprintln!("fancy-zones: window {address} never mapped; its rule was skipped");
        return;
    }

    let zone = zone.to_string();
    let mut args = vec![
        "fancy-zones".to_string(),
        "place".to_string(),
        "--address".to_string(),
        address.to_string(),
        "--zone".to_string(),
        zone,
    ];
    if let Some(layout) = layout {
        args.push("--layout".to_string());
        args.push(layout.to_string());
    }
    // The helper's output is the daemon's output: a note about a rule that
    // names a zone the layout does not have lands there rather than nowhere.
    let _ = std::process::Command::new(crate::watch::htlx_binary())
        .args(&args)
        .stdin(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn rules_are_read_from_the_options() {
        let rules = parse(&options(
            r#"
            [[rules]]
            class = "firefox"
            zone = 2

            [[rules]]
            title = "Inbox"
            zone = 1
            layout = "coding"
            "#,
        ));
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].class.as_deref(), Some("firefox"));
        assert_eq!(rules[0].title, None);
        assert_eq!(rules[0].zone, 2);
        assert_eq!(rules[0].layout, None);
        assert_eq!(rules[1].title.as_deref(), Some("Inbox"));
        assert_eq!(rules[1].zone, 1);
        assert_eq!(rules[1].layout.as_deref(), Some("coding"));
    }

    #[test]
    fn a_rule_without_a_zone_or_a_matcher_is_skipped() {
        let rules = parse(&options(
            r#"
            [[rules]]
            class = "kitty"

            [[rules]]
            zone = 1

            [[rules]]
            class = "firefox"
            zone = 0

            [[rules]]
            class = "firefox"
            zone = 1
            "#,
        ));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].class.as_deref(), Some("firefox"));
        assert!(parse(&toml::Table::new()).is_empty());
    }

    #[test]
    fn the_first_matching_rule_wins_on_class_or_title() {
        let rules = parse(&options(
            r#"
            [[rules]]
            class = "firefox"
            zone = 1

            [[rules]]
            title = "Inbox"
            zone = 2

            [[rules]]
            class = "fire"
            zone = 3
            "#,
        ));
        // The first rule, not the longest match, and a plain substring that
        // ignores case.
        assert_eq!(
            first_match(&rules, "Firefox", "Inbox - mail").map(|rule| rule.zone),
            Some(1)
        );
        assert_eq!(
            first_match(&rules, "thunderbird", "Inbox - mail").map(|rule| rule.zone),
            Some(2)
        );
        assert_eq!(first_match(&rules, "kitty", "~/src").map(|rule| rule.zone), None);
    }

    #[test]
    fn the_openwindow_payload_yields_address_class_and_title() {
        assert_eq!(
            parse_open("1a2b,3,kitty,~/src"),
            Some(("1a2b", "kitty", "~/src"))
        );
        // A title with commas in it stays whole.
        assert_eq!(
            parse_open("1a2b,3,kitty,Inbox - mail, 12 unread"),
            Some(("1a2b", "kitty", "Inbox - mail, 12 unread"))
        );
        assert_eq!(parse_open(",3,kitty,title"), None);
    }
}
