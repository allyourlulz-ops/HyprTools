//! Deterministic deep fuzz tests for the Hyprland parsers and geometry.

use htlx_core::config::Config;

use crate::binds::{self, parse_shortcut};
use crate::events::parse_line;
use crate::windows::{Monitor, Rect, Window};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() % bound as u64) as usize
        }
    }

    fn string(&mut self, alphabet: &[char], max_len: usize) -> String {
        let len = self.below(max_len + 1);
        let mut out = String::new();
        for _ in 0..len {
            if alphabet.is_empty() {
                break;
            }
            out.push(alphabet[self.below(alphabet.len())]);
        }
        out
    }
}

#[test]
fn deep_fuzz_shortcut_parser_and_fragment() {
    let alphabet: Vec<char> = "SUPER SHIFT CTRL ALT MOD4 mod1, t x1 +-=_\n\r\tabc/é".chars().collect();
    let mut rng = Rng::new(0x5a0_7c47);
    for _ in 0..30_000 {
        let text = rng.string(&alphabet, 32);
        if let Some(binding) = parse_shortcut(&text) {
            let shortcut = binding.to_shortcut();
            assert!(!shortcut.contains('\n') && !shortcut.contains('\r'));
            let back = parse_shortcut(&shortcut).expect("a parsed shortcut round trips");
            assert_eq!(back, binding);
        }
    }

    for _ in 0..1_000 {
        let mut config = Config::with_defaults();
        for _ in 0..rng.below(6) {
            let info = &htlx_core::MODULES[rng.below(htlx_core::MODULES.len())];
            let shortcut = rng.string(&alphabet, 24);
            config.set_shortcut(info.id, &shortcut);
        }
        let _ = binds::check(&config);
        let conf = binds::generate_conf(&config, "htlx");
        for line in conf.lines() {
            assert!(
                line.is_empty() || line.starts_with('#') || line.starts_with("bind = "),
                "injected line: {line:?}"
            );
        }
    }
}

#[test]
fn deep_fuzz_event_parser() {
    let alphabet: Vec<char> = ">>,abcdefghijklmnopqrstuvwxyz0123456789 -_/.é\n\r\t".chars().collect();
    let mut rng = Rng::new(0xe_7e17);
    for _ in 0..20_000 {
        let line = rng.string(&alphabet, 80);
        if let Some(event) = parse_line(&line) {
            assert!(!event.name.is_empty());
            let _ = event.address();
        }
    }
}

#[test]
fn deep_fuzz_geometry_and_json() {
    let alphabet: Vec<char> = "{}[]\":,0123456789-+.eEtruefalsnl \n\t".chars().collect();
    let mut rng = Rng::new(0x6e0_3e7);
    for _ in 0..10_000 {
        let text = rng.string(&alphabet, 140);
        let _ = serde_json::from_str::<Window>(&text);
        let _ = serde_json::from_str::<Monitor>(&text);
    }
    for _ in 0..20_000 {
        let monitor = Monitor {
            x: rng.next() as i64,
            y: rng.next() as i64,
            width: rng.next() as i64,
            height: rng.next() as i64,
            reserved: [
                rng.next() as i64,
                rng.next() as i64,
                rng.next() as i64,
                rng.next() as i64,
            ],
            ..Monitor::default()
        };
        let work = monitor.work_area();
        assert!(work.w >= 1.0 && work.h >= 1.0);
        let _ = monitor.rect();
        let _ = monitor.scale();

        let window = Window {
            at: [rng.next() as i64, rng.next() as i64],
            size: [rng.next() as i64, rng.next() as i64],
            ..Window::default()
        };
        let _ = window.rect();
        let _ = window.label();

        let value = f64::from_bits(rng.next());
        let rect = Rect::new(value, -value, rng.next() as f64, value / 3.0);
        let _ = rect.inset(value);
        let _ = rect.round();
        let _ = rect.center();
        let _ = rect.intersection(&rect);
        let _ = rect.contains(value, value);
    }
}
