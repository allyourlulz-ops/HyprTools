//! Linux key codes and their names.
//!
//! Only the codes HTLX actually emits or inspects are named; anything else is
//! rendered as `KEY_<n>` so a log line is still readable.

pub const KEY_ESC: u16 = 1;
pub const KEY_1: u16 = 2;
pub const KEY_0: u16 = 11;
pub const KEY_MINUS: u16 = 12;
pub const KEY_EQUAL: u16 = 13;
pub const KEY_BACKSPACE: u16 = 14;
pub const KEY_TAB: u16 = 15;
pub const KEY_Q: u16 = 16;
pub const KEY_A: u16 = 30;
pub const KEY_Z: u16 = 44;
pub const KEY_ENTER: u16 = 28;
pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_RIGHTSHIFT: u16 = 54;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_SPACE: u16 = 57;
pub const KEY_CAPSLOCK: u16 = 58;
pub const KEY_F1: u16 = 59;
pub const KEY_F12: u16 = 88;
pub const KEY_RIGHTCTRL: u16 = 97;
pub const KEY_RIGHTALT: u16 = 100;
pub const KEY_HOME: u16 = 102;
pub const KEY_UP: u16 = 103;
pub const KEY_LEFT: u16 = 105;
pub const KEY_RIGHT: u16 = 106;
pub const KEY_END: u16 = 107;
pub const KEY_DOWN: u16 = 108;
pub const KEY_DELETE: u16 = 111;
pub const KEY_LEFTMETA: u16 = 125;
pub const KEY_RIGHTMETA: u16 = 126;
pub const KEY_PRINT: u16 = 210;

pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;

pub const REL_X: u16 = 0;
pub const REL_Y: u16 = 1;
pub const REL_WHEEL: u16 = 8;

/// Names for the codes above, in one table so `code_name` and `name_to_code`
/// cannot drift apart.
pub static NAMES: &[(u16, &str)] = &[
    (KEY_ESC, "KEY_ESC"),
    (KEY_1, "KEY_1"),
    (KEY_0, "KEY_0"),
    (KEY_MINUS, "KEY_MINUS"),
    (KEY_EQUAL, "KEY_EQUAL"),
    (KEY_BACKSPACE, "KEY_BACKSPACE"),
    (KEY_TAB, "KEY_TAB"),
    (KEY_Q, "KEY_Q"),
    (KEY_A, "KEY_A"),
    (KEY_Z, "KEY_Z"),
    (KEY_ENTER, "KEY_ENTER"),
    (KEY_LEFTCTRL, "KEY_LEFTCTRL"),
    (KEY_LEFTSHIFT, "KEY_LEFTSHIFT"),
    (KEY_RIGHTSHIFT, "KEY_RIGHTSHIFT"),
    (KEY_LEFTALT, "KEY_LEFTALT"),
    (KEY_SPACE, "KEY_SPACE"),
    (KEY_CAPSLOCK, "KEY_CAPSLOCK"),
    (KEY_F1, "KEY_F1"),
    (KEY_F12, "KEY_F12"),
    (87, "KEY_F11"),
    (KEY_RIGHTCTRL, "KEY_RIGHTCTRL"),
    (KEY_RIGHTALT, "KEY_RIGHTALT"),
    (KEY_HOME, "KEY_HOME"),
    (KEY_UP, "KEY_UP"),
    (KEY_LEFT, "KEY_LEFT"),
    (KEY_RIGHT, "KEY_RIGHT"),
    (KEY_END, "KEY_END"),
    (KEY_DOWN, "KEY_DOWN"),
    (KEY_DELETE, "KEY_DELETE"),
    (KEY_LEFTMETA, "KEY_LEFTMETA"),
    (KEY_RIGHTMETA, "KEY_RIGHTMETA"),
    (KEY_PRINT, "KEY_PRINT"),
    (BTN_LEFT, "BTN_LEFT"),
    (BTN_RIGHT, "BTN_RIGHT"),
    (BTN_MIDDLE, "BTN_MIDDLE"),
];

/// Letter keys in QWERTY order, with their evdev codes.
const LETTERS: &[(u16, char)] = &[
    (KEY_A, 'A'),
    (48, 'B'),
    (46, 'C'),
    (32, 'D'),
    (18, 'E'),
    (33, 'F'),
    (34, 'G'),
    (35, 'H'),
    (23, 'I'),
    (36, 'J'),
    (37, 'K'),
    (38, 'L'),
    (50, 'M'),
    (49, 'N'),
    (24, 'O'),
    (25, 'P'),
    (KEY_Q, 'Q'),
    (19, 'R'),
    (31, 'S'),
    (20, 'T'),
    (22, 'U'),
    (47, 'V'),
    (17, 'W'),
    (45, 'X'),
    (21, 'Y'),
    (KEY_Z, 'Z'),
];

pub fn code_name(code: u16) -> String {
    for (value, name) in NAMES {
        if *value == code {
            return (*name).to_string();
        }
    }
    // F1–F10 are contiguous; F11 and F12 sit elsewhere and are in the table.
    if (KEY_F1..=68).contains(&code) {
        return format!("KEY_F{}", code - KEY_F1 + 1);
    }
    for (value, letter) in LETTERS {
        if *value == code {
            return format!("KEY_{letter}");
        }
    }
    format!("KEY_{code}")
}

pub fn name_to_code(name: &str) -> Option<u16> {
    let upper = name.trim().to_ascii_uppercase();
    for (value, candidate) in NAMES {
        if *candidate == upper {
            return Some(*value);
        }
    }
    if let Some(rest) = upper.strip_prefix("KEY_F") {
        if let Ok(number) = rest.parse::<u16>() {
            if (1..=12).contains(&number) {
                return Some(KEY_F1 + number - 1);
            }
        }
    }
    for (value, letter) in LETTERS {
        if format!("KEY_{letter}") == upper {
            return Some(*value);
        }
    }
    None
}

pub fn is_modifier(code: u16) -> bool {
    matches!(
        code,
        KEY_LEFTCTRL
            | KEY_RIGHTCTRL
            | KEY_LEFTSHIFT
            | KEY_RIGHTSHIFT
            | KEY_LEFTALT
            | KEY_RIGHTALT
            | KEY_LEFTMETA
            | KEY_RIGHTMETA
    )
}

/// Key code for a lowercase ASCII letter, for injection.
pub fn letter_code(letter: char) -> Option<u16> {
    let upper = letter.to_ascii_uppercase();
    LETTERS
        .iter()
        .find(|(_, candidate)| *candidate == upper)
        .map(|(value, _)| *value)
}

/// Whether that letter needs Shift on a US layout. Only used for the
/// accent characters Quick Accent emits.
pub fn needs_shift(letter: char) -> bool {
    letter.is_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        assert_eq!(code_name(KEY_A), "KEY_A");
        assert_eq!(name_to_code("KEY_SPACE"), Some(KEY_SPACE));
        assert_eq!(name_to_code("btn_left"), Some(BTN_LEFT));
        assert_eq!(name_to_code("KEY_NOPE"), None);
    }

    #[test]
    fn unnamed_letters_and_function_keys_still_read_well() {
        assert_eq!(code_name(31), "KEY_S");
        assert_eq!(code_name(60), "KEY_F2");
        assert_eq!(code_name(200), "KEY_200");
    }

    #[test]
    fn modifiers_are_recognised() {
        assert!(is_modifier(KEY_LEFTMETA));
        assert!(is_modifier(KEY_RIGHTSHIFT));
        assert!(!is_modifier(KEY_A));
        assert!(!is_modifier(BTN_LEFT));
    }

    #[test]
    fn letters_map_to_key_codes() {
        assert_eq!(letter_code('a'), Some(30));
        assert_eq!(letter_code('Z'), Some(44));
        assert_eq!(letter_code('1'), None);
        assert!(needs_shift('E'));
        assert!(!needs_shift('e'));
    }
}
