//! Deterministic deep fuzz tests for the utilities' pure parsers.

use crate::clipboard;
use crate::cliphist;
use crate::fancyzones::{self, ZoneRect};
use crate::hosts;
use crate::mwb::{self, Edge, Message};
use crate::preview;
use crate::registry;
use crate::run;
use crate::scene::Rgba;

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

    fn bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.below(max_len + 1);
        (0..len).map(|_| self.next() as u8).collect()
    }
}

#[test]
fn deep_fuzz_clipboard_markup() {
    let alphabet: Vec<char> =
        "<>&;#xX0123456789abcdefABCDEFamp lt gt quot nbsp ndash mdash/! \n\r\t\"'é🔥"
            .chars()
            .collect();
    let mut rng = Rng::new(0xc11b_0a4d);
    for _ in 0..25_000 {
        let text = rng.string(&alphabet, 120);
        let _ = clipboard::strip_markup(&text);
    }
    // Pathological tag-like input used to scan quadratically.
    let hostile = "<a".repeat(20_000);
    let _ = clipboard::strip_markup(&hostile);
}

#[test]
fn deep_fuzz_hosts_parser() {
    let alphabet: Vec<char> =
        "0123456789abcdefABCDEF::.# \t\r\n-—é/".chars().collect();
    let mut rng = Rng::new(0x40_5755);
    for _ in 0..15_000 {
        let text = rng.string(&alphabet, 220);
        let lines = hosts::parse(&text);
        let _ = hosts::validate(&lines);
        let rendered = hosts::render(&lines);
        let reparsed = hosts::parse(&rendered);
        assert_eq!(reparsed, lines, "render/parse must be stable");
        let _ = hosts::is_valid_hostname(&text);
        let _ = hosts::is_valid_address(&text);
    }
}

#[test]
fn deep_fuzz_registry_and_diff() {
    let alphabet: Vec<char> = "[]=#/abcdefghijklmnopqrstuvwxyz0123456789 \t\r\n=\"'é".chars().collect();
    let mut rng = Rng::new(0x4e915_7);
    for _ in 0..15_000 {
        let text = rng.string(&alphabet, 200);
        let current = registry::parse(&text);
        let proposed = registry::parse(&rng.string(&alphabet, 200));
        let lines = registry::diff(&current, &proposed);
        for line in &lines {
            let _ = line.render();
        }
    }
}

#[test]
fn deep_fuzz_colour_parsing() {
    let alphabet: Vec<char> = "#0123456789abcdefABCDEFxyz \t\né".chars().collect();
    let mut rng = Rng::new(0xc010_2);
    for _ in 0..20_000 {
        let text = rng.string(&alphabet, 24);
        if let Some(colour) = Rgba::from_hex(&text) {
            assert!((0.0..=1.0).contains(&colour.r));
            assert!((0.0..=1.0).contains(&colour.g));
            assert!((0.0..=1.0).contains(&colour.b));
            assert!((0.0..=1.0).contains(&colour.a));
            let hex = colour.to_hex();
            assert_eq!(hex.len(), 7);
            assert!(hex.starts_with('#'));
        }
        let colour = Rgba::rgba(
            f64::from_bits(rng.next()),
            f64::from_bits(rng.next()),
            f64::from_bits(rng.next()),
            f64::from_bits(rng.next()),
        );
        let _ = colour.to_hex();
        let _ = colour.with_alpha(f64::from_bits(rng.next()));
    }
}

#[test]
fn deep_fuzz_calculator_and_fuzzy_matcher() {
    let alphabet: Vec<char> = "0123456789+-*/%^(). \t\n".chars().collect();
    let mut rng = Rng::new(0xca1c_01);
    for _ in 0..20_000 {
        let text = rng.string(&alphabet, 90);
        if let Some(value) = run::eval_expr(&text) {
            assert!(value.is_finite(), "{text:?} -> {value}");
        }
    }
    for depth in [1usize, 8, 63, 64, 65, 500, 2000] {
        let nested = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        let _ = run::eval_expr(&nested);
    }
    let query_alphabet: Vec<char> = "abcXYZ 01-_.é🔥".chars().collect();
    for _ in 0..10_000 {
        let query = rng.string(&query_alphabet, 32);
        let text = rng.string(&query_alphabet, 80);
        let _ = run::fuzzy_score(&query, &text);
        let _ = run::strip_field_codes(&text);
    }
}

#[test]
fn deep_fuzz_fancyzones_validation() {
    let mut rng = Rng::new(0xf2_20e5);
    for _ in 0..20_000 {
        let random_number = |rng: &mut Rng| match rng.below(8) {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => f64::NEG_INFINITY,
            3 => 0.0,
            4 => 1.0,
            _ => f64::from_bits(rng.next()),
        };
        let zones: Vec<ZoneRect> = (0..rng.below(5))
            .map(|_| ZoneRect::new(
                random_number(&mut rng),
                random_number(&mut rng),
                random_number(&mut rng),
                random_number(&mut rng),
            ))
            .collect();
        let problems = fancyzones::validate(&zones);
        let has_non_finite = zones.iter().any(|zone| {
            !zone.x.is_finite() || !zone.y.is_finite() || !zone.w.is_finite() || !zone.h.is_finite()
        });
        if has_non_finite {
            assert!(problems.iter().any(|problem| problem.contains("non-finite")));
        }
        let _ = fancyzones::hit_test(&zones, (random_number(&mut rng), random_number(&mut rng)), (0.05, 0.05));
        if let Some(zone) = zones.first() {
            let _ = fancyzones::move_zone(zone, (random_number(&mut rng), random_number(&mut rng)));
            let _ = fancyzones::resize_zone(zone, fancyzones::Edge::Left, (random_number(&mut rng), random_number(&mut rng)));
        }
        let _ = fancyzones::slug(&rng.string(&"abcXYZ 012é-".chars().collect::<Vec<char>>(), 30));
    }
}

#[test]
fn deep_fuzz_mwb_wire_and_geometry() {
    let alphabet: Vec<char> =
        "{}[]\":,abcdefghijklmnopqrstuvwxyz0123456789-+._\n\r\té".chars().collect();
    let mut rng = Rng::new(0x3b_0fde5);
    for _ in 0..15_000 {
        let line = rng.string(&alphabet, 180);
        let _ = serde_json::from_str::<Message>(&line);
        let _ = Edge::parse(&line);
    }
    for _ in 0..5_000 {
        let text = rng.string(&alphabet, 60);
        let messages = [
            Message::Key { c: rng.next() as u16, v: rng.next() as i32 },
            Message::Button { c: rng.next() as u16, v: rng.next() as i32 },
            Message::Move { dx: rng.next() as i32, dy: rng.next() as i32 },
            Message::Scroll { d: rng.next() as i32 },
            Message::Hello { version: rng.next() as u32, host: text.clone() },
            Message::Enter {
                edge: text.clone(),
                offset: (rng.next() % 1_000_000) as f64 / 4.0,
            },
            Message::Return {
                offset: (rng.next() % 1_000_000) as f64 / 4.0,
            },
            Message::Clipboard { text: text.clone() },
        ];
        for message in messages {
            let line = serde_json::to_string(&message).unwrap();
            let back: Message = serde_json::from_str(&line).unwrap();
            assert_eq!(back, message);
        }
    }
    for _ in 0..10_000 {
        let bounds = htlx_hypr::Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let offset = match rng.below(5) {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => f64::NEG_INFINITY,
            _ => rng.next() as f64 / 1e15,
        };
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let point = mwb::point_on(edge, bounds, offset);
            assert!(point.0.is_finite() && point.1.is_finite());
            let along = mwb::along(edge, bounds, point);
            assert!(along.is_finite() && (0.0..=1.0).contains(&along));
        }
        let _ = mwb::warp_step((0.0, 0.0), (offset, -offset), offset);
        let _ = mwb::desktop_bounds(&[bounds]);
    }
}

#[test]
fn deep_fuzz_cliphist_and_preview() {
    let mut rng = Rng::new(0xc11b_0157);
    for _ in 0..5_000 {
        let data = rng.bytes(2000);
        let mime = rng.string(&"text/plainimage/png".chars().collect::<Vec<char>>(), 20);
        let _ = cliphist::preview(cliphist::Kind::Text, &mime, &data);
        let _ = cliphist::preview(cliphist::Kind::Image, &mime, &data);
        let _ = cliphist::format_size(rng.next());
    }
    let markdown_alphabet: Vec<char> =
        "#*_`[]()<>-!\\ \n\té🔥abc0123".chars().collect();
    for _ in 0..2_000 {
        let text = rng.string(&markdown_alphabet, 200);
        let _ = preview::markdown_spans(&text);
    }
}

#[test]
fn corrupt_cliphist_index_is_repaired_and_exhaustion_is_an_error() {
    let dir = std::env::temp_dir().join(format!("htlx-fuzz-cliphist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("7.data"), b"one").unwrap();
    let entry = |preview: &str| {
        serde_json::json!({
            "id": 7,
            "kind": "text",
            "mime": "text/plain",
            "bytes": 3,
            "preview": preview,
            "pinned": false,
            "time": "2026-01-01 00:00",
        })
    };
    let index = serde_json::json!({
        "next": u64::MAX,
        "entries": [entry("first"), entry("second")],
    });
    std::fs::write(dir.join("index.json"), index.to_string()).unwrap();

    let mut store = cliphist::Store::open(dir.clone()).unwrap();
    assert_eq!(store.entries().len(), 1, "duplicate ids are dropped");
    let err = store
        .add(cliphist::Kind::Text, "text/plain", b"new", 50)
        .unwrap_err()
        .to_string();
    assert!(err.contains("run out"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
