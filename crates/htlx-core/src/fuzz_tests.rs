//! Deterministic deep fuzz tests for the pure parsers and readers.
//!
//! No external fuzzing dependency: a fixed-seed xorshift generator produces
//! valid, malformed and adversarial inputs so `cargo test` can run the same
//! corpus on every machine. A panic or an unbounded reader fails the test.

use crate::config::Config;
use crate::protocol::{Request, Response};
use crate::schedule::{parse_day, parse_time, Schedule};
use crate::util::read_line_limited;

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
fn deep_fuzz_limited_line_reader() {
    let mut rng = Rng::new(0x11ad_e55);
    for _ in 0..20_000 {
        let len = rng.below(300);
        let mut data = Vec::with_capacity(len);
        for _ in 0..len {
            let byte = match rng.below(8) {
                0 => b'\n',
                1 => b'\r',
                2 => 0,
                3 => 0xff,
                4 => b'a' + rng.below(26) as u8,
                _ => rng.next() as u8,
            };
            data.push(byte);
        }
        let limit = 1 + rng.below(64);
        let capacity = 1 + rng.below(16);
        let mut reader = std::io::BufReader::with_capacity(capacity, &data[..]);
        let mut lines = 0usize;
        loop {
            match read_line_limited(&mut reader, limit) {
                Ok(None) => break,
                Ok(Some(line)) => {
                    assert!(line.len() <= limit, "line of {} > {limit}", line.len());
                    lines += 1;
                    assert!(lines <= data.len() + 1);
                }
                Err(err) => {
                    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
                    break;
                }
            }
        }
    }
}

#[test]
fn deep_fuzz_schedule_parsing_and_activity() {
    let alphabet: Vec<char> = "monTueWedThuFriSatSun0123456789:+- .é\t\n".chars().collect();
    let mut rng = Rng::new(0x5c4e_d01e);
    for _ in 0..20_000 {
        let text = rng.string(&alphabet, 24);
        let _ = parse_day(&text);
        let _ = parse_time(&text);
    }
    for _ in 0..20_000 {
        let schedule = Schedule {
            name: "fuzz".into(),
            days: vec![(rng.below(7) + 1) as u8],
            start: rng.below(1440) as u16,
            end: rng.below(1440) as u16,
        };
        let weekday = (rng.next() & 0xff) as u8;
        let minute = (rng.next() & 0xffff) as u16;
        let active = schedule.active(weekday, minute);
        if weekday == 0 {
            assert_eq!(active, schedule.active(1, minute));
        } else if weekday > 7 {
            assert_eq!(active, schedule.active(7, minute));
        }
    }
}

#[test]
fn deep_fuzz_protocol_json() {
    let alphabet: Vec<char> = "{}[]\":,abc123truefalsnl-_. cmd\té\n".chars().collect();
    let mut rng = Rng::new(0x90_70c0_1);
    for _ in 0..10_000 {
        let line = rng.string(&alphabet, 180);
        let _ = serde_json::from_str::<Request>(&line);
        let _ = serde_json::from_str::<Response>(&line);
    }
    for _ in 0..2_000 {
        let cmd = rng.string(&alphabet, 32);
        let request = Request::new(cmd.clone()).arg("key", line_value(&mut rng)).id(rng.next());
        let encoded = request.to_line().unwrap();
        assert_eq!(encoded.matches('\n').count(), 1);
        let decoded: Request = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.cmd, cmd);
        assert_eq!(decoded.id, request.id);
        assert_eq!(decoded.args, request.args);

        let data = line_value(&mut rng);
        let response = if rng.next() & 1 == 0 {
            Response::ok(Some(1), data.clone())
        } else {
            Response::err(None, cmd.clone())
        };
        let decoded: Response = serde_json::from_str(&response.to_line().unwrap()).unwrap();
        assert_eq!(decoded.ok, response.ok);
        assert_eq!(decoded.into_result().is_ok(), response.ok);
    }
}

fn line_value(rng: &mut Rng) -> serde_json::Value {
    match rng.below(5) {
        0 => serde_json::Value::Null,
        1 => serde_json::Value::Bool(rng.next() & 1 == 0),
        2 => serde_json::Value::from(rng.next() as i64),
        3 => serde_json::Value::from((rng.next() % 1_000_000) as f64 / 8.0),
        _ => serde_json::Value::String(format!("v{}", rng.next())),
    }
}

#[test]
fn deep_fuzz_config_toml_parsing() {
    let alphabet: Vec<char> = "[]=.\"{}abc_123truefalse \n\t\\é#-".chars().collect();
    let mut rng = Rng::new(0xc0_f19);
    for _ in 0..5_000 {
        let text = rng.string(&alphabet, 400);
        let _ = toml::from_str::<Config>(&text);
    }

    let mut config = Config::with_defaults();
    for _ in 0..2_000 {
        let info = &crate::MODULES[rng.below(crate::MODULES.len())];
        let key = ["x", "y", "option", "presets", "profiles"][rng.below(5)];
        let value = match rng.below(4) {
            0 => toml::Value::String(rng.string(&alphabet, 40)),
            1 => toml::Value::Integer(rng.next() as i64),
            2 => toml::Value::Float(f64::from_bits(rng.next())),
            _ => toml::Value::Boolean(rng.next() & 1 == 0),
        };
        config.set_option(info.id, key, value);
        let _ = config.to_toml();
        let _ = config.shortcut(info.id);
        let _ = config.keybinds();
    }
    let _ = config.shortcut("missing-module");
    let _ = config.enabled("missing-module");
    let _ = config.module("missing-module");
}
