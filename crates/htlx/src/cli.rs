//! Minimal flag parsing for `htlx`.
//!
//! Hand-rolled on purpose: the CLI has ~25 subcommands, all of which take a few
//! flags, and a parser this small keeps the binary free of a large dependency
//! that would need to be audited and kept current.

#[derive(Debug, Default)]
pub struct Args {
    flags: Vec<(String, Option<String>)>,
    pub positional: Vec<String>,
}

impl Args {
    /// `--flag`, `--flag=value`, `--flag value`, `-f`, and bare words.
    pub fn parse(items: &[String]) -> Self {
        let mut args = Args::default();
        let mut index = 0;
        while index < items.len() {
            let item = &items[index];
            if let Some(body) = item.strip_prefix("--") {
                if let Some((name, value)) = body.split_once('=') {
                    args.flags.push((name.to_string(), Some(value.to_string())));
                } else {
                    let next = items.get(index + 1);
                    let takes_value = next
                        .map(|candidate| !candidate.starts_with('-') || candidate == "-")
                        .unwrap_or(false);
                    if takes_value {
                        args.flags
                            .push((body.to_string(), Some(next.unwrap().clone())));
                        index += 1;
                    } else {
                        args.flags.push((body.to_string(), None));
                    }
                }
            } else if let Some(body) = item.strip_prefix('-') {
                if body.is_empty() {
                    args.positional.push(item.clone());
                } else if body.starts_with(|c: char| c.is_ascii_digit()) {
                    // A negative number, not a short flag.
                    args.positional.push(item.clone());
                } else if let Some((name, value)) = body.split_once('=') {
                    args.flags.push((name.to_string(), Some(value.to_string())));
                } else {
                    let next = items.get(index + 1);
                    let takes_value = next
                        .map(|candidate| !candidate.starts_with('-'))
                        .unwrap_or(false);
                    if takes_value && body.len() > 0 {
                        args.flags
                            .push((body.to_string(), Some(next.unwrap().clone())));
                        index += 1;
                    } else {
                        args.flags.push((body.to_string(), None));
                    }
                }
            } else {
                args.positional.push(item.clone());
            }
            index += 1;
        }
        args
    }

    pub fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(key, _)| key == name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.as_deref())
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.value(name).and_then(|value| value.parse().ok())
    }

    /// A flag that may be spelled two ways.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn any(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.has(name))
    }

    pub fn value_any(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|name| self.value(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(items: &[&str]) -> Args {
        Args::parse(&items.iter().map(|item| item.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn positional_words_are_kept_in_order() {
        let args = parse(&["resize", "a.png", "b.png"]);
        assert_eq!(args.positional, vec!["resize", "a.png", "b.png"]);
        assert!(args.flags.is_empty());
    }

    #[test]
    fn long_flags_take_the_next_value() {
        let args = parse(&["--format", "hex", "--copy"]);
        assert_eq!(args.value("format"), Some("hex"));
        assert!(args.has("copy"));
        assert_eq!(args.value("copy"), None);
    }

    #[test]
    fn equals_form_works_too() {
        let args = parse(&["--width=50%", "--out=/tmp/x"]);
        assert_eq!(args.value("width"), Some("50%"));
        assert_eq!(args.value("out"), Some("/tmp/x"));
    }

    #[test]
    fn short_flags_take_values() {
        let args = parse(&["-w", "800", "-f", "webp", "photo.png"]);
        assert_eq!(args.value("w"), Some("800"));
        assert_eq!(args.value("f"), Some("webp"));
        assert_eq!(args.positional, vec!["photo.png"]);
    }

    #[test]
    fn a_flag_followed_by_another_flag_has_no_value() {
        let args = parse(&["--indefinite", "--minutes", "5"]);
        assert!(args.has("indefinite"));
        assert_eq!(args.value("indefinite"), None);
        assert_eq!(args.number::<u32>("minutes"), Some(5));
    }

    #[test]
    fn negative_numbers_are_not_swallowed_as_flags() {
        let args = parse(&["--threshold", "-5"]);
        // `-5` starts with a dash, so it stays positional; the caller sees a
        // missing value rather than a silent misparse.
        assert_eq!(args.value("threshold"), None);
        assert_eq!(args.positional, vec!["-5"]);
    }

    #[test]
    fn aliases_lookup() {
        let args = parse(&["--lang", "deu"]);
        assert_eq!(args.value_any(&["language", "lang"]), Some("deu"));
        assert!(args.any(&["nope", "lang"]));
    }
}
