//! Drag-to-snap for FancyZones.
//!
//! Two jobs, both driven by Hyprland's own events:
//!
//! * track which modifiers are held, so "hold the configured modifier while
//!   dragging" can actually be checked — Hyprland reports no modifier state, so
//!   the keyboards are read directly;
//! * notice a window being dragged, from a burst of `movewindow` events for the
//!   same window, and hand that one drag to `htlx fancy-zones drag-snap`, which
//!   follows it, highlights the target zone and does the snap.
//!
//! Working out which zone a point is in belongs with the layout maths, so it
//! happens in that one short-lived helper rather than here; the daemon never
//! needs to know a zone from a rectangle.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use htlx_input::evdev::{self, EV_KEY};
use htlx_input::keys::{
    KEY_LEFTALT, KEY_LEFTCTRL, KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_RIGHTALT, KEY_RIGHTCTRL,
    KEY_RIGHTMETA, KEY_RIGHTSHIFT,
};

use crate::state::Shared;

pub const MOD_SUPER: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_CTRL: u8 = 4;
pub const MOD_SHIFT: u8 = 8;

/// `"SUPER"` → its bit, for the configured modifier.
pub fn modifier_bit(name: &str) -> Option<u8> {
    match name.trim().to_ascii_uppercase().as_str() {
        "SUPER" | "META" | "WIN" => Some(MOD_SUPER),
        "ALT" => Some(MOD_ALT),
        "CTRL" | "CONTROL" => Some(MOD_CTRL),
        "SHIFT" => Some(MOD_SHIFT),
        _ => None,
    }
}

pub fn bit_for_code(code: u16) -> Option<u8> {
    match code {
        KEY_LEFTMETA | KEY_RIGHTMETA => Some(MOD_SUPER),
        KEY_LEFTALT | KEY_RIGHTALT => Some(MOD_ALT),
        KEY_LEFTCTRL | KEY_RIGHTCTRL => Some(MOD_CTRL),
        KEY_LEFTSHIFT | KEY_RIGHTSHIFT => Some(MOD_SHIFT),
        _ => None,
    }
}

/// A window is being dragged if this many moves arrive within `DRAG_GAP`.
const MOVES_FOR_DRAG: usize = 3;

/// Moves further apart than this belong to different drags.
const DRAG_GAP: Duration = Duration::from_millis(500);

/// After starting a helper, ignore this window for a moment: the snap itself
/// emits two moves, and they must not start a second session.
const SPAWN_COOLDOWN: Duration = Duration::from_millis(1500);

struct Session {
    address: String,
    moves: usize,
    last: Instant,
}

/// Keep a bitmask of the modifiers currently held.
pub fn modifier_loop(shared: Arc<Shared>) {
    loop {
        if shared.stopping() {
            return;
        }
        if !snap_armed(&shared) {
            shared.release_modifiers();
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }

        let keyboards: Vec<_> = evdev::devices()
            .into_iter()
            .filter(|path| evdev::is_keyboard(path))
            .collect();
        if keyboards.is_empty() {
            // Without read access to the input devices the modifier cannot be
            // checked, so drag-to-snap stays inert. The dashboard says why.
            std::thread::sleep(Duration::from_secs(10));
            continue;
        }

        let mut readers: Vec<htlx_input::Reader> = keyboards
            .iter()
            .filter_map(|path| htlx_input::Reader::open(path).ok())
            .collect();
        if readers.is_empty() {
            std::thread::sleep(Duration::from_secs(10));
            continue;
        }
        shared.release_modifiers();

        let mut buffer = Vec::new();
        while !readers.is_empty() && !shared.stopping() && snap_armed(&shared) {
            for reader in readers.iter_mut() {
                let Ok(_) = reader.read(&mut buffer) else {
                    continue;
                };
                for event in buffer.drain(..) {
                    if event.kind != EV_KEY {
                        continue;
                    }
                    let Some(bit) = bit_for_code(event.code) else {
                        continue;
                    };
                    if event.value == 0 {
                        shared.modifiers.fetch_and(!bit, Ordering::SeqCst);
                    } else {
                        // 1 is a press, 2 an autorepeat; both mean "held".
                        shared.modifiers.fetch_or(bit, Ordering::SeqCst);
                    }
                }
            }
        }
        shared.release_modifiers();
    }
}

/// Notice a dragged window and start one helper for it.
pub fn drag_loop(shared: Arc<Shared>) {
    loop {
        if shared.stopping() {
            return;
        }
        let Some(hypr) = shared.hypr.clone() else {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        let Ok(mut stream) = htlx_hypr::EventStream::connect(&hypr) else {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };

        let mut session: Option<Session> = None;
        let mut focused: Option<String> = None;
        let mut last_spawn = Instant::now() - SPAWN_COOLDOWN;

        while let Some(event) = stream.next_event() {
            if shared.stopping() {
                return;
            }

            if event.name == "activewindowv2" {
                focused = event.address().map(str::to_string);
                continue;
            }
            if !matches!(event.name.as_str(), "movewindow" | "movewindowv2") {
                continue;
            }
            if !snap_armed(&shared) {
                session = None;
                continue;
            }

            // `movewindowv2` carries the address; the older `movewindow` does
            // not, so fall back to the window that has focus — the one being
            // dragged.
            let address = event
                .address()
                .map(str::to_string)
                .or_else(|| focused.clone());
            let Some(address) = address else {
                continue;
            };

            let now = Instant::now();
            let mut current = match session.take() {
                Some(previous)
                    if previous.address == address
                        && now.duration_since(previous.last) <= DRAG_GAP =>
                {
                    previous
                }
                _ => Session {
                    address: address.clone(),
                    moves: 0,
                    last: now,
                },
            };
            current.moves += 1;
            current.last = now;

            if current.moves >= MOVES_FOR_DRAG
                && now.duration_since(last_spawn) >= SPAWN_COOLDOWN
                && modifier_held(&shared)
            {
                start_helper(&address);
                last_spawn = now;
                // One helper per drag: the next burst is a new session.
                session = None;
                continue;
            }
            session = Some(current);
        }

        // The event socket closed; a new session will reconnect.
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn snap_armed(shared: &Shared) -> bool {
    let config = shared.config();
    config.enabled("fancy-zones") && config.module("fancy-zones").bool_or("snap_on_drag", false)
}

/// The modifier to watch, as a bit. Read once per drag burst rather than per
/// event, so a key press storm cannot hammer the configuration lock.
fn configured_modifier(shared: &Shared) -> Option<u8> {
    let name = shared
        .config()
        .module("fancy-zones")
        .str_or("snap_modifier", "SUPER");
    modifier_bit(&name)
}

fn modifier_held(shared: &Shared) -> bool {
    match configured_modifier(shared) {
        Some(bit) => shared.modifiers.load(Ordering::SeqCst) & bit != 0,
        None => false,
    }
}

fn start_helper(address: &str) {
    let binary = crate::watch::htlx_binary();
    let _ = std::process::Command::new(binary)
        .args(["fancy-zones", "drag-snap", "--address", address])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_names_map_to_their_bits() {
        assert_eq!(modifier_bit("SUPER"), Some(MOD_SUPER));
        assert_eq!(modifier_bit("alt"), Some(MOD_ALT));
        assert_eq!(modifier_bit("Control"), Some(MOD_CTRL));
        assert_eq!(modifier_bit("SHIFT"), Some(MOD_SHIFT));
        assert_eq!(modifier_bit("HYPER"), None);
    }

    #[test]
    fn key_codes_map_to_modifier_bits() {
        assert_eq!(bit_for_code(KEY_LEFTMETA), Some(MOD_SUPER));
        assert_eq!(bit_for_code(KEY_RIGHTMETA), Some(MOD_SUPER));
        assert_eq!(bit_for_code(KEY_LEFTALT), Some(MOD_ALT));
        assert_eq!(bit_for_code(KEY_RIGHTCTRL), Some(MOD_CTRL));
        assert_eq!(bit_for_code(KEY_RIGHTSHIFT), Some(MOD_SHIFT));
        assert_eq!(bit_for_code(30), None, "a letter is not a modifier");
    }

    #[test]
    fn bits_are_independent_so_several_can_be_held() {
        let mut mask = 0u8;
        mask |= MOD_SUPER;
        mask |= MOD_SHIFT;
        assert_ne!(mask & MOD_SUPER, 0);
        assert_ne!(mask & MOD_SHIFT, 0);
        assert_eq!(mask & MOD_ALT, 0);

        // Releasing one leaves the other.
        mask &= !MOD_SHIFT;
        assert_ne!(mask & MOD_SUPER, 0);
        assert_eq!(mask & MOD_SHIFT, 0);
    }

    #[test]
    fn all_four_modifiers_are_distinct() {
        let bits = [MOD_SUPER, MOD_ALT, MOD_CTRL, MOD_SHIFT];
        for (index, bit) in bits.iter().enumerate() {
            assert_eq!(*bit, 1 << index, "bits must be a contiguous mask");
        }
    }
}
