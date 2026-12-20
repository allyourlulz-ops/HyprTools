//! Clipboard access through `wl-clipboard`, with the plain-text cleanup that
//! "Paste as Plain Text" is actually about.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use htlx_core::util;

fn have_wl_clipboard() -> bool {
    util::which("wl-copy") && util::which("wl-paste")
}

/// Put text on the clipboard.
pub fn copy(text: &str) -> Result<()> {
    util::require_tool("wl-copy", "wl-clipboard")?;
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting wl-copy")?;
    child
        .stdin
        .as_mut()
        .context("wl-copy closed its input")?
        .write_all(text.as_bytes())
        .context("writing to wl-copy")?;
    let output = child.wait_with_output().context("waiting for wl-copy")?;
    if !output.status.success() {
        bail!(
            "wl-copy failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Put a file's contents on the clipboard with an explicit MIME type.
pub fn copy_file(path: &Path, mime: &str) -> Result<()> {
    util::require_tool("wl-copy", "wl-clipboard")?;
    let bytes = std::fs::read(path).context("reading the file to copy")?;
    let mut child = Command::new("wl-copy")
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("starting wl-copy")?;
    child
        .stdin
        .as_mut()
        .context("wl-copy closed its input")?
        .write_all(&bytes)
        .context("writing to wl-copy")?;
    let status = child.wait().context("waiting for wl-copy")?;
    if !status.success() {
        bail!("wl-copy failed with {status}");
    }
    Ok(())
}

/// The clipboard's text, whichever text flavour it offers.
pub fn paste() -> Result<String> {
    util::require_tool("wl-paste", "wl-clipboard")?;
    if !have_wl_clipboard() {
        bail!("wl-paste is present but wl-copy is not; install wl-clipboard");
    }
    let types = util::run_allow_failure("wl-paste", &["--list-types"])?;
    // Prefer a real text type over a converted one.
    let preferred = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING"]
        .iter()
        .find(|candidate| types.lines().any(|line| line.trim() == **candidate));

    match preferred {
        Some(mime) => {
            let output = Command::new("wl-paste")
                .arg("--no-newline")
                .arg("--type")
                .arg(mime)
                .output()
                .context("running wl-paste")?;
            if !output.status.success() {
                return Ok(String::new());
            }
            Ok(String::from_utf8_lossy(&output.stdout).to_string())
        }
        None => util::run_allow_failure("wl-paste", &["--no-newline"]),
    }
}

/// Plain text out of whatever is on the clipboard.
pub fn paste_plain() -> Result<String> {
    let raw = paste()?;
    Ok(strip_markup(&raw))
}

/// Does the clipboard hold an image?
pub fn has_image() -> bool {
    util::run_allow_failure("wl-paste", &["--list-types"])
        .map(|types| types.lines().any(|line| line.trim().starts_with("image/")))
        .unwrap_or(false)
}

/// Strip HTML markup and decode the entities that survive a copy from a
/// browser or a word processor. Text that is not markup is returned as-is,
/// including text that merely contains a `<`.
pub fn strip_markup(input: &str) -> String {
    let trimmed = input.trim_start();
    let looks_like_html = trimmed.starts_with('<') && contains_tag(trimmed);

    let text = if looks_like_html {
        strip_tags(trimmed)
    } else {
        input.to_string()
    };
    decode_entities(&text)
}

fn contains_tag(input: &str) -> bool {
    // A tag is `<` followed by a letter or `/` or `!`, closed by `>`.
    let bytes = input.as_bytes();
    let Some(last_gt) = bytes.iter().rposition(|&byte| byte == b'>') else {
        return false;
    };
    for index in 0..bytes.len().saturating_sub(1) {
        if bytes[index] != b'<' || last_gt <= index + 1 {
            continue;
        }
        let next = bytes[index + 1];
        if next.is_ascii_alphabetic() || next == b'/' || next == b'!' {
            return true;
        }
    }
    false
}

fn strip_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '<'
            && matches!(
                chars.peek(),
                Some(next) if next.is_ascii_alphabetic() || *next == '/' || *next == '!'
            )
        {
            let mut tag = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
                tag.push(inner);
            }
            if closed && is_block_tag(&tag) && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            continue;
        }
        out.push(character);
    }
    // Collapse runs of blank lines left behind by removed blocks.
    let mut lines: Vec<&str> = out
        .lines()
        .map(|line| line.trim_end())
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        lines.push("");
    }
    lines.join("\n")
}

/// Tags that end a line of text when the markup is dropped.
fn is_block_tag(tag: &str) -> bool {
    let name: String = tag
        .trim()
        .trim_start_matches('/')
        .chars()
        .take_while(|character| character.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "p" | "div"
            | "br"
            | "li"
            | "ul"
            | "ol"
            | "tr"
            | "table"
            | "blockquote"
            | "pre"
            | "hr"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "dt"
            | "dd"
            | "figure"
            | "figcaption"
    )
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = match tail.find(';') {
            Some(index) if index <= 10 => index,
            _ => {
                out.push('&');
                rest = &tail[1..];
                continue;
            }
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            other => other
                .strip_prefix("#x")
                .or_else(|| other.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| other.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(character) => {
                out.push(character);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_passes_through_untouched() {
        assert_eq!(strip_markup("hello world"), "hello world");
        assert_eq!(strip_markup("a < b and b > c"), "a < b and b > c");
        assert_eq!(strip_markup(""), "");
    }

    #[test]
    fn html_is_reduced_to_its_text() {
        let html = "<p>Hello <b>world</b></p><p>Second line</p>";
        assert_eq!(strip_markup(html), "Hello world\nSecond line");
    }

    #[test]
    fn entities_are_decoded() {
        assert_eq!(strip_markup("<p>a &amp; b &lt;c&gt;</p>"), "a & b <c>");
        assert_eq!(strip_markup("&#65;&#x42;"), "AB");
        assert_eq!(strip_markup("&nbsp;x"), " x");
    }

    #[test]
    fn a_stray_ampersand_is_kept() {
        assert_eq!(strip_markup("AT&T and R&D"), "AT&T and R&D");
        assert_eq!(strip_markup("5 & 6"), "5 & 6");
    }

    #[test]
    fn blank_html_lines_collapse() {
        assert_eq!(strip_markup("<div>a</div><div></div><div>b</div>"), "a\nb");
    }

    #[test]
    fn tag_detection_is_linear_on_hostile_input() {
        let hostile = "<a".repeat(50_000);
        assert_eq!(strip_markup(&hostile).len(), hostile.len());
    }

    #[test]
    fn copying_without_wl_clipboard_explains_itself() {
        if util::which("wl-copy") {
            return;
        }
        let err = copy("x").unwrap_err();
        assert!(err.to_string().contains("wl-clipboard"), "{err}");
    }
}
