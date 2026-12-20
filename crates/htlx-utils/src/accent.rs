//! Quick Accent.
//!
//! The PowerToys behaviour is "hold a letter, pick an accent, release". That
//! needs a key grab, which needs the `input` group; the picker itself does not.
//! So HTLX offers both: a picker that always works, and a listener that watches
//! for long presses and opens the picker for you.

use anyhow::{bail, Context, Result};

use htlx_core::util;
use htlx_input::evdev::EV_KEY;
use htlx_input::{devices, is_modifier, Reader};

use crate::scene::Rgba;
use crate::{overlay, Ctx};

/// Accented forms for the letters that have any, in the order they are shown.
pub fn variants(base: char) -> &'static [char] {
    match base.to_ascii_lowercase() {
        'a' => &['á', 'à', 'â', 'ä', 'ã', 'å', 'æ', 'ā'],
        'c' => &['ç', 'ć', 'č', 'ĉ'],
        'e' => &['é', 'è', 'ê', 'ë', 'ē', 'ę', 'ě'],
        'i' => &['í', 'ì', 'î', 'ï', 'ī', 'į'],
        'n' => &['ñ', 'ń', 'ň'],
        'o' => &['ó', 'ò', 'ô', 'ö', 'õ', 'ø', 'œ', 'ō'],
        's' => &['ß', 'ś', 'š', 'ş'],
        'u' => &['ú', 'ù', 'û', 'ü', 'ū', 'ů'],
        'y' => &['ý', 'ÿ', 'ŷ'],
        'z' => &['ź', 'ž', 'ż'],
        'l' => &['ł', 'ľ'],
        _ => &[],
    }
}

/// Every letter the picker offers.
pub fn letters() -> Vec<char> {
    ('a'..='z').filter(|letter| !variants(*letter).is_empty()).collect()
}

/// Case the picker's output like the source letter.
pub fn with_case(base: char, accent: char) -> char {
    if base.is_ascii_uppercase() {
        accent.to_uppercase().next().unwrap_or(accent)
    } else {
        accent
    }
}

pub struct Options {
    /// Where to write the chosen character, for the long-press listener.
    pub out: Option<std::path::PathBuf>,
    /// Open with these accents instead of the full alphabet.
    pub base: Option<char>,
}

pub fn run(ctx: &Ctx, options: Options) -> Result<()> {
    let initial: Vec<char> = match options.base {
        Some(base) if !variants(base).is_empty() => variants(base).to_vec(),
        _ => letters(),
    };
    let out = options.out.clone();
    let chosen: std::rc::Rc<std::cell::Cell<Option<char>>> = std::rc::Rc::new(std::cell::Cell::new(None));

    // Lay the accents out in a grid of up to 8 columns, centred on the monitor
    // over a frozen copy of the screen. (Without a backdrop the fullscreen window
    // showed black: a compositor does not draw the windows behind a fullscreen
    // one, so the "leave the application visible" idea never worked.)
    let columns = initial.len().clamp(1, 8);
    let cell = 84.0;
    let rows = initial.len().div_ceil(columns).max(1);
    let width = columns as f64 * cell;
    let height = rows as f64 * cell + 52.0;
    let monitor = ctx.hypr().ok().and_then(|hypr| hypr.focused_monitor().ok());
    let shot = monitor
        .as_ref()
        .and_then(|monitor| crate::capture::capture_monitor(monitor).ok());
    let backdrop = shot.as_ref().map(|shot| shot.path.clone());
    let (ox, oy) = match &monitor {
        Some(monitor) => (
            ((monitor.width as f64 / monitor.scale()) - width).max(0.0) / 2.0,
            ((monitor.height as f64 / monitor.scale()) - height).max(0.0) / 2.0,
        ),
        None => (0.0, 0.0),
    };

    {
        let chosen = chosen.clone();
        let items = initial.clone();
        // The picker is centred rather than fullscreen: it is a palette, not a
        // screen takeover, and it leaves the application visible behind it.
        overlay::Overlay::new(overlay::OverlayConfig {
            title: "HTLX Quick Accent".into(),
            backdrop,
            crosshair: false,
            ..Default::default()
        })
        .run(move |event, scene, control| {
            match event {
                overlay::Event::Key(key) => {
                    // A digit picks that entry; anything else cancels.
                    match key.parse::<usize>() {
                        Ok(number) if number >= 1 && number <= items.len() => {
                            chosen.set(Some(items[number - 1]));
                            control.quit_ok();
                            return;
                        }
                        _ => {
                            control.quit_with(1);
                            return;
                        }
                    }
                }
                overlay::Event::Press { x, y, .. } => {
                    let (x, y) = (*x - ox, *y - oy);
                    if x < 0.0 || x >= width || y < 40.0 || y >= height {
                        control.quit_with(1);
                        return;
                    }
                    let column = (x / cell) as usize;
                    let row = ((y - 40.0) / cell) as usize;
                    if column < columns {
                        let index = row * columns + column;
                        if let Some(character) = items.get(index) {
                            chosen.set(Some(*character));
                            control.quit_ok();
                            return;
                        }
                    }
                }
                _ => {}
            }

            scene.clear();
            scene.filled(ox, oy, width, height, Rgba::PANEL);
            scene.text(
                ox + 16.0,
                oy + 28.0,
                "Quick Accent",
                Rgba::ACCENT,
                18.0,
                crate::scene::Align::Left,
            );
            for (index, character) in items.iter().enumerate() {
                let column = index % columns;
                let row = index / columns;
                let x = ox + column as f64 * cell;
                let y = oy + 40.0 + row as f64 * cell;
                scene.filled(
                    x + 4.0,
                    y + 4.0,
                    cell - 8.0,
                    cell - 8.0,
                    Rgba::WHITE.with_alpha(0.06),
                );
                scene.text(
                    x + cell / 2.0,
                    y + cell / 2.0 + 14.0,
                    character.to_string(),
                    Rgba::WHITE,
                    34.0,
                    crate::scene::Align::Center,
                );
                scene.text(
                    x + cell / 2.0,
                    y + cell - 12.0,
                    (index + 1).to_string(),
                    Rgba::WHITE.with_alpha(0.35),
                    11.0,
                    crate::scene::Align::Center,
                );
            }
        })?;
    }
    drop(shot);

    let Some(character) = chosen.get() else {
        return Ok(());
    };

    if let Some(path) = out {
        std::fs::write(&path, character.to_string())
            .with_context(|| format!("writing {}", path.display()))?;
    }
    println!("{character}");
    Ok(())
}
/// Watch keyboards for a long press and open the picker for that letter.
pub fn listen() -> Result<()> {
    util::require_tool("wtype", "wtype")?;
    let keyboards: Vec<_> = devices()
        .into_iter()
        .filter(|path| htlx_input::evdev::is_keyboard(path))
        .collect();
    if keyboards.is_empty() {
        bail!(
            "no readable keyboard: add your user to the `input` group and log in again"
        );
    }

    let hold = std::time::Duration::from_millis(320);
    let mut readers: Vec<Reader> = keyboards
        .iter()
        .filter_map(|path| Reader::open(path).ok())
        .collect();
    println!("Quick Accent is watching for long presses. Ctrl+C to stop.");

    let mut buffer = Vec::new();
    let mut pressed_at: Option<(u16, char, std::time::Instant)> = None;
    loop {
        for reader in readers.iter_mut() {
            let Ok(_) = reader.read(&mut buffer) else {
                continue;
            };
            for event in buffer.drain(..) {
                if event.kind != EV_KEY {
                    continue;
                }
                if is_modifier(event.code) {
                    continue;
                }
                let Some(letter) = code_to_letter(event.code) else {
                    continue;
                };
                if event.is_press() {
                    pressed_at = Some((event.code, letter, std::time::Instant::now()));
                } else if event.is_release() {
                    if let Some((code, letter, started)) = pressed_at.take() {
                        if code == event.code && started.elapsed() >= hold {
                            if let Ok(character) = pick(letter) {
                                // The letter already reached the application,
                                // so remove it before typing the accent.
                                let _ = util::run("wtype", &["-k", "BackSpace"]);
                                let _ = util::run("wtype", &[&character]);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn pick(base: char) -> Result<String> {
    let out = htlx_core::paths::cache_file("accent-choice.txt");
    let _ = std::fs::remove_file(&out);
    let base_text = base.to_string();
    let status = std::process::Command::new(std::env::current_exe()?)
        .args(["quick-accent", "--base", &base_text])
        .arg("--out")
        .arg(&out)
        .status()
        .context("opening the accent picker")?;
    if !status.success() {
        bail!("the picker was cancelled");
    }
    let chosen = std::fs::read_to_string(&out).unwrap_or_default();
    let chosen = chosen.trim().chars().next().context("no accent chosen")?;
    Ok(with_case(base, chosen).to_string())
}

fn code_to_letter(code: u16) -> Option<char> {
    // Letter and punctuation codes of a US layout, 30..=53, plus the bottom
    // row's letters. Anything else (space, digits, function keys) is not a
    // letter and has no accents.
    const LETTERS: [(u16, char); 26] = [
        (30, 'a'),
        (48, 'b'),
        (46, 'c'),
        (32, 'd'),
        (18, 'e'),
        (33, 'f'),
        (34, 'g'),
        (35, 'h'),
        (23, 'i'),
        (36, 'j'),
        (37, 'k'),
        (38, 'l'),
        (50, 'm'),
        (49, 'n'),
        (24, 'o'),
        (25, 'p'),
        (16, 'q'),
        (19, 'r'),
        (31, 's'),
        (20, 't'),
        (22, 'u'),
        (47, 'v'),
        (17, 'w'),
        (45, 'x'),
        (21, 'y'),
        (44, 'z'),
    ];
    LETTERS
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, letter)| *letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_cover_the_common_letters() {
        assert!(variants('e').contains(&'é'));
        assert!(variants('n').contains(&'ñ'));
        assert!(variants('o').contains(&'ö'));
        assert!(variants('q').is_empty());
        assert!(letters().contains(&'a'));
        assert!(!letters().contains(&'q'));
    }

    #[test]
    fn case_is_preserved() {
        assert_eq!(with_case('e', 'é'), 'é');
        assert_eq!(with_case('E', 'é'), 'É');
        assert_eq!(with_case('A', 'å'), 'Å');
    }

    #[test]
    fn letter_codes_map_to_the_right_keys() {
        assert_eq!(code_to_letter(30), Some('a'));
        assert_eq!(code_to_letter(50), Some('m'));
        assert_eq!(code_to_letter(44), Some('z'));
        assert_eq!(code_to_letter(57), None, "space is not a letter");
    }

    #[test]
    fn every_letter_has_a_working_code() {
        let mut missing = Vec::new();
        for letter in letters() {
            let found = (16u16..=60).any(|code| code_to_letter(code) == Some(letter));
            if !found {
                missing.push(letter);
            }
        }
        // All the vowels and the accented consonants must be reachable.
        for letter in ['a', 'e', 'i', 'o', 'u', 'n', 'c', 's', 'y', 'z', 'l'] {
            assert!(!missing.contains(&letter), "{letter} has no key code");
        }
        assert!(missing.is_empty(), "unreachable letters: {missing:?}");
    }
}
