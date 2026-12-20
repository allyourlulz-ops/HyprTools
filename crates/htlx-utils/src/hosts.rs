//! Host File Editor.
//!
//! The file is parsed into lines that remember their original text, so an entry
//! the editor does not understand survives a save untouched. Writing goes
//! through `pkexec`, always after a timestamped backup.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};

use htlx_core::util;

pub const HOSTS_PATH: &str = "/etc/hosts";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub ip: String,
    pub names: Vec<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Entry(Entry),
    Comment(String),
    Blank,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub line: usize,
    pub message: String,
}

/// Parse the hosts file, keeping every line's original shape.
pub fn parse(text: &str) -> Vec<Line> {
    text.lines()
        .map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Line::Blank;
            }
            if trimmed.starts_with('#') {
                return Line::Comment(raw.trim_end().to_string());
            }
            // Split off a trailing comment, but only outside of a name.
            let (body, comment) = match raw.find('#') {
                Some(index) => (
                    raw[..index].trim_end(),
                    Some(raw[index..].trim_end().to_string()),
                ),
                None => (raw.trim_end(), None),
            };
            let mut parts = body.split_whitespace();
            let Some(ip) = parts.next() else {
                return Line::Blank;
            };
            let names: Vec<String> = parts.map(|name| name.to_string()).collect();
            Line::Entry(Entry {
                ip: ip.to_string(),
                names,
                comment,
            })
        })
        .collect()
}

pub fn render(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        match line {
            Line::Blank => out.push('\n'),
            Line::Comment(text) => {
                out.push_str(text);
                out.push('\n');
            }
            Line::Entry(entry) => {
                out.push_str(&entry.ip);
                for name in &entry.names {
                    out.push('\t');
                    out.push_str(name);
                }
                if let Some(comment) = &entry.comment {
                    out.push('\t');
                    out.push_str(comment);
                }
                out.push('\n');
            }
        }
    }
    out
}

/// Problems that would stop a resolver or hide a typo.
pub fn validate(lines: &[Line]) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut seen_names: HashMap<String, (usize, String)> = HashMap::new();

    for (index, line) in lines.iter().enumerate() {
        let number = index + 1;
        let Line::Entry(entry) = line else {
            continue;
        };
        if !is_valid_address(&entry.ip) {
            issues.push(Issue {
                line: number,
                message: format!("`{}` is not an IPv4 or IPv6 address", entry.ip),
            });
        }
        if entry.names.is_empty() {
            issues.push(Issue {
                line: number,
                message: "entry has an address but no hostname".into(),
            });
        }
        for name in &entry.names {
            if !is_valid_hostname(name) {
                issues.push(Issue {
                    line: number,
                    message: format!("`{name}` is not a valid hostname"),
                });
            }
            let key = name.to_ascii_lowercase();
            if let Some((first, first_ip)) = seen_names.get(&key) {
                // `localhost` is customarily listed for both the IPv4 and the
                // IPv6 loopback; any other repetition is a mistake.
                if !families_differ(first_ip, &entry.ip) {
                    issues.push(Issue {
                        line: number,
                        message: format!("`{name}` is already defined on line {first}"),
                    });
                }
            } else {
                seen_names.insert(key, (number, entry.ip.clone()));
            }
        }
    }
    issues
}

/// True when both addresses are valid and one is IPv4 and the other IPv6.
fn families_differ(first: &str, second: &str) -> bool {
    fn family(address: &str) -> Option<bool> {
        match address.parse::<std::net::IpAddr>().ok()? {
            std::net::IpAddr::V4(_) => Some(false),
            std::net::IpAddr::V6(_) => Some(true),
        }
    }
    matches!((family(first), family(second)), (Some(a), Some(b)) if a != b)
}

pub fn is_valid_address(address: &str) -> bool {
    address.parse::<std::net::IpAddr>().is_ok()
}

pub fn is_valid_hostname(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    name.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

pub fn read() -> Result<String> {
    std::fs::read_to_string(HOSTS_PATH)
        .with_context(|| format!("reading {HOSTS_PATH} — this needs no special privilege"))
}

/// Write the file through pkexec, after backing it up.
pub fn write(text: &str) -> Result<PathBuf> {
    let issues = validate(&parse(text));
    if !issues.is_empty() {
        let detail = issues
            .iter()
            .map(|issue| format!("  line {}: {}", issue.line, issue.message))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("refusing to write a hosts file with problems:\n{detail}");
    }
    util::require_tool("pkexec", "polkit")?;

    let backup = PathBuf::from(format!(
        "{HOSTS_PATH}.htlx-backup-{}",
        util::timestamp()
    ));
    let copied = std::process::Command::new("pkexec")
        .args(["cp", "-a", HOSTS_PATH])
        .arg(&backup)
        .status()
        .context("running pkexec cp")?;
    if !copied.success() {
        bail!("could not back up {HOSTS_PATH}; nothing was changed");
    }

    write_via_tee(text)?;
    Ok(backup)
}

fn write_via_tee(text: &str) -> Result<()> {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = std::process::Command::new("pkexec")
        .args(["tee", HOSTS_PATH])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("running pkexec tee")?;
    child
        .stdin
        .as_mut()
        .context("pkexec closed its input")?
        .write_all(text.as_bytes())
        .context("writing to pkexec")?;
    let status = child.wait().context("waiting for pkexec")?;
    if !status.success() {
        bail!("writing {HOSTS_PATH} failed; the backup is untouched");
    }
    Ok(())
}

pub enum Action {
    Show,
    Validate,
    Add { ip: String, names: Vec<String> },
    Remove { hostname: String },
    Gui,
}

pub fn run(action: Action) -> Result<()> {
    match action {
        Action::Show => {
            let text = read()?;
            print!("{text}");
            if !text.ends_with('\n') {
                println!();
            }
            Ok(())
        }
        Action::Validate => {
            let text = read()?;
            let issues = validate(&parse(&text));
            if issues.is_empty() {
                println!("{HOSTS_PATH} is valid.");
                return Ok(());
            }
            for issue in issues {
                println!("line {}: {}", issue.line, issue.message);
            }
            std::process::exit(65);
        }
        Action::Add { ip, names } => {
            if !is_valid_address(&ip) {
                bail!("`{ip}` is not an IP address");
            }
            if names.iter().any(|name| !is_valid_hostname(name)) {
                bail!("one of the hostnames is not valid");
            }
            let mut lines = parse(&read()?);
            lines.push(Line::Entry(Entry {
                ip,
                names,
                comment: None,
            }));
            let backup = write(&render(&lines))?;
            println!("Added. Previous file kept at {}", backup.display());
            Ok(())
        }
        Action::Remove { hostname } => {
            let mut lines = parse(&read()?);
            let mut removed = 0;
            for line in lines.iter_mut() {
                if let Line::Entry(entry) = line {
                    let original = entry.names.len();
                    entry
                        .names
                        .retain(|name| !name.eq_ignore_ascii_case(&hostname));
                    if entry.names.len() != original {
                        removed += 1;
                        // An entry with no names left would be invalid, so the
                        // whole line goes.
                        if entry.names.is_empty() {
                            *line = Line::Blank;
                        }
                    }
                }
            }
            if removed == 0 {
                println!("No entry mentions {hostname}.");
                return Ok(());
            }
            let backup = write(&render(&lines))?;
            println!(
                "Removed {hostname}. Previous file kept at {}",
                backup.display()
            );
            Ok(())
        }
        Action::Gui => gui(),
    }
}

fn gui() -> Result<()> {
    use gtk::prelude::*;

    gtk::init().context("GTK could not open a display")?;
    let window = gtk::Window::builder()
        .title("HTLX Host File Editor — /etc/hosts")
        .default_width(760)
        .default_height(560)
        .build();

    let container = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    toolbar.set_margin_top(8);
    toolbar.set_margin_start(8);
    toolbar.set_margin_end(8);

    let status = gtk::Label::new(Some("Changes are validated before they are written."));
    status.set_xalign(0.0);
    status.set_hexpand(true);
    status.set_wrap(true);

    let save = gtk::Button::with_label("Save to /etc/hosts");
    let revalidate = gtk::Button::with_label("Check");

    toolbar.append(&status);
    toolbar.append(&revalidate);
    toolbar.append(&save);
    container.append(&toolbar);

    let view = gtk::TextView::new();
    view.set_monospace(true);
    view.set_margin_top(8);
    view.set_margin_start(8);
    view.set_margin_end(8);
    view.set_margin_bottom(8);
    let body = read().unwrap_or_default();
    view.buffer().set_text(&body);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&view));
    scroller.set_vexpand(true);
    container.append(&scroller);
    window.set_child(Some(&container));

    {
        let buffer = view.buffer();
        let status = status.clone();
        revalidate.connect_clicked(move |_| report_issues(&buffer, &status));
    }
    {
        let buffer = view.buffer();
        let status = status.clone();
        let window = window.clone();
        save.connect_clicked(move |_| {
            let start = buffer.start_iter();
            let end = buffer.end_iter();
            let text = buffer.text(&start, &end, true).to_string();
            match write(&text) {
                Ok(backup) => {
                    status.set_text(&format!("Saved. Previous file kept at {}", backup.display()));
                    window.set_title(Some("HTLX Host File Editor — /etc/hosts"));
                }
                Err(err) => {
                    status.set_text(&format!("Not saved: {err}"));
                    report_issues(&buffer, &status);
                }
            }
        });
    }

    window.present();
    let main_loop = gtk::glib::MainLoop::new(None, false);
    let quitter = main_loop.clone();
    // close-request, not just destroy: the handlers above keep clones of the
    // window, so its destroy signal never fired and the process stayed running
    // after the window closed.
    {
        let quitter = quitter.clone();
        window.connect_close_request(move |_| {
            quitter.quit();
            gtk::glib::Propagation::Proceed
        });
    }
    window.connect_destroy(move |_| quitter.quit());
    main_loop.run();
    Ok(())
}

fn report_issues(buffer: &gtk::TextBuffer, status: &gtk::Label) {
    use gtk::prelude::*;

    let start = buffer.start_iter();
    let end = buffer.end_iter();
    let text = buffer.text(&start, &end, true).to_string();
    let issues = validate(&parse(&text));
    if issues.is_empty() {
        status.set_text("No problems found.");
    } else {
        let first = &issues[0];
        status.set_text(&format!(
            "{} problem(s); line {}: {}",
            issues.len(),
            first.line,
            first.message
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
127.0.0.1\tlocalhost
127.0.1.1\tworkstation.local\tworkstation

# The following lines are desirable for IPv6 capable hosts
::1     localhost ip6-localhost ip6-loopback
10.0.0.5 dev.internal # staging box
";

    #[test]
    fn parses_entries_comments_and_blanks() {
        let lines = parse(SAMPLE);
        let entries: Vec<&Entry> = lines
            .iter()
            .filter_map(|line| match line {
                Line::Entry(entry) => Some(entry),
                _ => None,
            })
            .collect();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].names, vec!["localhost"]);
        assert_eq!(entries[1].names.len(), 2);
        assert_eq!(entries[2].ip, "::1");
        assert_eq!(entries[3].ip, "10.0.0.5");
        assert_eq!(entries[3].comment.as_deref(), Some("# staging box"));
        assert!(lines.iter().any(|line| matches!(line, Line::Comment(_))));
    }

    #[test]
    fn round_trips_a_real_file() {
        let lines = parse(SAMPLE);
        let rendered = render(&lines);
        let reparsed = parse(&rendered);
        assert_eq!(lines, reparsed);
        // Comments and blank lines survive.
        assert!(rendered.contains("# The following lines"));
    }

    #[test]
    fn validation_catches_the_usual_mistakes() {
        let bad = parse("999.0.0.1 bogus\n10.0.0.1\n10.0.0.4 duplicate.name\n10.0.0.2 duplicate.name\n10.0.0.3 -oops\n");
        let issues = validate(&bad);
        let messages: Vec<String> = issues.iter().map(|issue| issue.message.clone()).collect();
        assert!(messages.iter().any(|m| m.contains("not an IPv4")), "{messages:?}");
        assert!(messages.iter().any(|m| m.contains("no hostname")), "{messages:?}");
        assert!(messages.iter().any(|m| m.contains("already defined")), "{messages:?}");
        assert!(messages.iter().any(|m| m.contains("not a valid hostname")), "{messages:?}");
    }

    #[test]
    fn the_sample_file_is_valid() {
        assert!(validate(&parse(SAMPLE)).is_empty());
    }

    #[test]
    fn addresses_are_checked_properly() {
        assert!(is_valid_address("127.0.0.1"));
        assert!(is_valid_address("::1"));
        assert!(!is_valid_address("127.0.0.256"));
        assert!(!is_valid_address("localhost"));
    }

    #[test]
    fn hostname_rules() {
        assert!(is_valid_hostname("example.com"));
        assert!(is_valid_hostname("my_host"));
        assert!(!is_valid_hostname(""));
        assert!(!is_valid_hostname("-leading"));
        assert!(!is_valid_hostname("spaces here"));
        assert!(!is_valid_hostname("emoji😀.com"));
    }

    #[test]
    fn writing_invalid_content_is_refused_before_touching_anything() {
        // Validation runs before pkexec is invoked, so this fails fast and
        // without a password prompt.
        let err = write("not-an-ip host\n").unwrap_err().to_string();
        assert!(err.contains("refusing to write"), "{err}");
    }
}
