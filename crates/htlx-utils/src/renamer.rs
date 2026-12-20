//! HyprRename: batch renaming with a preview, and an undo log.
//!
//! Search-and-replace is the default; `--regex` switches to a regular
//! expression. Nothing is renamed until the plan has been shown, and every run
//! writes the reverse mapping so `--undo` can put everything back.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use regex::{Regex, RegexBuilder};

use htlx_core::{paths, util};

pub struct Options {
    pub pattern: String,
    pub replacement: String,
    pub regex: bool,
    pub ignore_case: bool,
    /// Rename directories inside the selection too.
    pub recursive: bool,
    pub apply: bool,
    /// Prefix each result with a counter, starting here.
    pub number_from: Option<u32>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            replacement: String::new(),
            regex: false,
            ignore_case: false,
            recursive: false,
            apply: false,
            number_from: None,
        }
    }
}

/// A saved search-and-replace rule from `[modules.hypr-rename.options.presets]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub search: String,
    pub replace: String,
    pub regex: bool,
    pub ignore_case: bool,
}

impl Preset {
    /// The rename options this preset runs with. The flags that are not part
    /// of a preset — recursion, applying, numbering — come from the caller.
    pub fn options(&self, recursive: bool, apply: bool, number_from: Option<u32>) -> Options {
        Options {
            pattern: self.search.clone(),
            replacement: self.replace.clone(),
            regex: self.regex,
            ignore_case: self.ignore_case,
            recursive,
            apply,
            number_from,
        }
    }
}

/// The presets saved in the module options.
///
/// A preset needs a name and a search text; one without them is skipped with
/// a note rather than making the rest unusable.
pub fn presets(options: &toml::Table) -> Vec<Preset> {
    let Some(values) = options.get("presets").and_then(|value| value.as_array()) else {
        return Vec::new();
    };
    let mut saved = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let number = index + 1;
        let Some(table) = value.as_table() else {
            eprintln!("hypr-rename: preset {number} is not a table; skipped");
            continue;
        };
        let text = |key: &str| {
            table
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::to_string)
        };
        let name = text("name")
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty());
        let search = text("search");
        let (Some(name), Some(search)) = (name, search) else {
            eprintln!("hypr-rename: preset {number} needs a name and a search; skipped");
            continue;
        };
        if search.is_empty() {
            eprintln!("hypr-rename: preset `{name}` has an empty search; skipped");
            continue;
        }
        saved.push(Preset {
            name,
            search,
            replace: text("replace").unwrap_or_default(),
            regex: table
                .get("regex")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
            ignore_case: table
                .get("ignore_case")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
        });
    }
    saved
}

/// The saved preset called `name`.
pub fn find<'a>(saved: &'a [Preset], name: &str) -> Option<&'a Preset> {
    saved.iter().find(|preset| preset.name == name)
}

/// What to say about a name no preset has: list the ones that exist.
pub fn unknown_preset(name: &str, saved: &[Preset]) -> String {
    let names: Vec<&str> = saved.iter().map(|preset| preset.name.as_str()).collect();
    if names.is_empty() {
        format!("no preset `{name}`: there are no presets in [modules.hypr-rename.options.presets]")
    } else {
        format!("no preset `{name}`: the saved presets are {}", names.join(", "))
    }
}

/// Build the matching expression. A plain pattern is escaped, so `.` in a
/// filename is a dot and not "any character".
pub fn build(pattern: &str, regex: bool, ignore_case: bool) -> Result<Regex> {
    if pattern.is_empty() {
        bail!("the search pattern is empty");
    }
    let source = if regex {
        pattern.to_string()
    } else {
        regex::escape(pattern)
    };
    RegexBuilder::new(&source)
        .case_insensitive(ignore_case)
        .build()
        .with_context(|| format!("`{pattern}` is not a valid regular expression"))
}

/// The new file name for one input.
pub fn new_name(name: &str, expression: &Regex, replacement: &str, number: Option<u32>) -> String {
    let replaced = expression.replace_all(name, replacement).to_string();
    match number {
        Some(index) => format!("{index:02} {replaced}"),
        None => replaced,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub from: PathBuf,
    pub to: PathBuf,
}

impl Plan {
    pub fn describe(&self) -> String {
        format!(
            "{} → {}",
            self.from.file_name().unwrap_or_default().to_string_lossy(),
            self.to.file_name().unwrap_or_default().to_string_lossy()
        )
    }
}

/// Expand a selection into files, honouring `--recursive`.
pub fn expand(targets: &[PathBuf], recursive: bool) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for target in targets {
        if target.is_file() {
            files.push(target.clone());
        } else if target.is_dir() {
            if recursive {
                for entry in walkdir::WalkDir::new(target)
                    .follow_links(false)
                    .into_iter()
                    .filter_map(|entry| entry.ok())
                {
                    if entry.file_type().is_file() {
                        files.push(entry.into_path());
                    }
                }
            } else {
                for entry in std::fs::read_dir(target)
                    .with_context(|| format!("reading {}", target.display()))?
                    .flatten()
                {
                    if entry.path().is_file() {
                        files.push(entry.path());
                    }
                }
            }
        } else {
            bail!("{} does not exist", target.display());
        }
    }
    files.sort();
    Ok(files)
}

/// Work out every rename without touching the filesystem.
pub fn plan(files: &[PathBuf], options: &Options) -> Result<Vec<Plan>> {
    let expression = build(&options.pattern, options.regex, options.ignore_case)?;
    let mut plans = Vec::new();
    let mut counter = options.number_from;

    for file in files {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let renamed = new_name(&name, &expression, &options.replacement, counter);
        if let Some(index) = counter.as_mut() {
            *index = index.saturating_add(1);
        }
        if renamed == name || renamed.is_empty() {
            continue;
        }
        let to = file.with_file_name(renamed);
        plans.push(Plan {
            from: file.clone(),
            to,
        });
    }

    // Two files landing on the same name would silently lose one.
    let mut seen: Vec<String> = Vec::new();
    for plan in &plans {
        let key = plan.to.to_string_lossy().to_string();
        if seen.contains(&key) {
            bail!("two files would be renamed to {key}; refine the pattern");
        }
        if plan.to.exists() && !plans.iter().any(|other| other.from == plan.to) {
            bail!("{} already exists", plan.to.display());
        }
        seen.push(key);
    }
    Ok(plans)
}

pub fn run(targets: Vec<PathBuf>, options: Options) -> Result<()> {
    let files = expand(&targets, options.recursive)?;
    let plans = plan(&files, &options)?;

    if plans.is_empty() {
        println!("Nothing to rename.");
        return Ok(());
    }

    for plan in &plans {
        println!("{}", plan.describe());
    }

    if !options.apply {
        println!();
        println!("{} rename(s) planned. Add --apply to do it.", plans.len());
        return Ok(());
    }

    execute(&plans)?;
    println!();
    println!("Renamed {} file(s). Undo with `htlx hypr-rename --undo`.", plans.len());
    Ok(())
}

/// Perform the renames, writing an undo record first.
pub fn execute(plans: &[Plan]) -> Result<()> {
    let log = paths::cache_file(&format!("rename-undo-{}.txt", util::timestamp()));
    let mut record = String::new();
    for plan in plans {
        record.push_str(&format!(
            "{}\t{}\n",
            plan.to.display(),
            plan.from.display()
        ));
    }
    std::fs::write(&log, record).with_context(|| format!("writing {}", log.display()))?;

    for plan in plans {
        std::fs::rename(&plan.from, &plan.to).with_context(|| {
            format!("renaming {} to {}", plan.from.display(), plan.to.display())
        })?;
    }
    Ok(())
}

/// Revert the most recent run.
pub fn undo() -> Result<usize> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(paths::cache_dir())
        .context("reading the cache directory")?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with("rename-undo-"))
                .unwrap_or(false)
        })
        .collect();
    logs.sort();
    let Some(log) = logs.last() else {
        println!("Nothing to undo.");
        return Ok(0);
    };

    let text = std::fs::read_to_string(log)?;
    let mut restored = 0;
    for line in text.lines() {
        let Some((now, before)) = line.split_once('\t') else {
            continue;
        };
        if Path::new(now).exists() && !Path::new(before).exists() {
            std::fs::rename(now, before)
                .with_context(|| format!("restoring {before}"))?;
            restored += 1;
        }
    }
    std::fs::remove_file(log).ok();
    println!("Restored {restored} name(s).");
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(pattern: &str, replacement: &str) -> Options {
        Options {
            pattern: pattern.into(),
            replacement: replacement.into(),
            ..Default::default()
        }
    }

    #[test]
    fn plain_patterns_are_literal() {
        let expression = build("IMG.", false, false).unwrap();
        assert_eq!(
            new_name("IMG.2024.png", &expression, "photo", None),
            "photo2024.png"
        );
        // A dot is a dot, not "any character".
        assert_eq!(
            new_name("IMGX2024.png", &expression, "photo", None),
            "IMGX2024.png"
        );
    }

    #[test]
    fn regex_patterns_and_captures_work() {
        let expression = build(r"^(\d+)-(.+)\.jpg$", true, false).unwrap();
        assert_eq!(
            new_name("2024-holiday.jpg", &expression, "$2 ($1).jpg", None),
            "holiday (2024).jpg"
        );
    }

    #[test]
    fn case_insensitive_matching() {
        let expression = build("draft", false, true).unwrap();
        assert_eq!(new_name("Draft-v2.md", &expression, "final", None), "final-v2.md");
    }

    #[test]
    fn numbering_prefixes_in_order() {
        let expression = build("^", true, false).unwrap();
        assert_eq!(new_name("a.txt", &expression, "", Some(3)), "03 a.txt");
    }

    #[test]
    fn invalid_regex_is_reported() {
        assert!(build("([", true, false).is_err());
        assert!(build("", false, false).is_err());
    }

    #[test]
    fn plan_skips_unchanged_names_and_orders_results() {
        let dir = std::env::temp_dir().join(format!("htlx-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a-1.txt", "a-2.txt", "b.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let mut settings = options("a-", "a_");
        settings.number_from = None;

        let files = expand(&[dir.clone()], false).unwrap();
        let plans = plan(&files, &settings).unwrap();
        assert_eq!(plans.len(), 2, "{plans:?}");
        assert!(plans[0].to.ends_with("a_1.txt"));
        assert!(plans[1].to.ends_with("a_2.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collisions_are_refused_before_anything_moves() {
        let dir = std::env::temp_dir().join(format!("htlx-rename-collide-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("one.txt"), b"x").unwrap();
        std::fs::write(dir.join("two.txt"), b"x").unwrap();

        let files = expand(&[dir.clone()], false).unwrap();
        let settings = options("one", "two");
        let err = plan(&files, &settings).unwrap_err().to_string();
        assert!(err.contains("already exists") || err.contains("renamed to"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn execute_then_undo_restores_the_names() {
        let dir = std::env::temp_dir().join(format!("htlx-rename-undo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.txt"), b"x").unwrap();

        let plans = vec![Plan {
            from: dir.join("old.txt"),
            to: dir.join("new.txt"),
        }];
        execute(&plans).unwrap();
        assert!(dir.join("new.txt").exists());

        undo().unwrap();
        assert!(dir.join("old.txt").exists(), "undo failed to restore");
        assert!(!dir.join("new.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recursive_expansion_finds_nested_files() {
        let dir = std::env::temp_dir().join(format!("htlx-rename-rec-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("top.txt"), b"x").unwrap();
        std::fs::write(dir.join("nested/deep.txt"), b"x").unwrap();

        assert_eq!(expand(&[dir.clone()], false).unwrap().len(), 1);
        assert_eq!(expand(&[dir.clone()], true).unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn options_from(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn presets_are_read_with_their_flags() {
        let saved = presets(&options_from(
            r#"
            [[presets]]
            name = "screenshots"
            search = "Screenshot"
            replace = "shot"
            ignore_case = true

            [[presets]]
            name = "dates"
            search = '^(\d{4})-(\d{2})-(\d{2}) '
            replace = "$1_$2_$3_"
            regex = true

            [[presets]]
            name = "strip"
            search = " copy"
            "#,
        ));
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0].name, "screenshots");
        assert_eq!(saved[0].search, "Screenshot");
        assert_eq!(saved[0].replace, "shot");
        assert!(!saved[0].regex);
        assert!(saved[0].ignore_case);
        assert!(saved[1].regex);
        assert!(!saved[1].ignore_case);
        assert_eq!(saved[2].replace, "");
        assert!(!saved[2].regex);
        assert!(!saved[2].ignore_case);
    }

    #[test]
    fn a_preset_without_a_name_or_search_is_skipped() {
        let saved = presets(&options_from(
            r#"
            [[presets]]
            search = "x"

            [[presets]]
            name = "empty"

            [[presets]]
            name = "blank"
            search = ""

            [[presets]]
            name = "good"
            search = "a"
            "#,
        ));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "good");
        assert!(presets(&toml::Table::new()).is_empty());
    }

    #[test]
    fn a_preset_runs_with_the_flags_it_was_saved_with() {
        let saved = presets(&options_from(
            r#"
            [[presets]]
            name = "screenshots"
            search = "Screenshot"
            replace = "shot"
            ignore_case = true
            "#,
        ));
        let preset = find(&saved, "screenshots").unwrap();
        let settings = preset.options(true, false, Some(3));
        assert_eq!(settings.pattern, "Screenshot");
        assert_eq!(settings.replacement, "shot");
        assert!(settings.ignore_case);
        assert!(!settings.regex);
        assert!(settings.recursive);
        assert!(!settings.apply);
        assert_eq!(settings.number_from, Some(3));

        // The options it builds really rename.
        let expression = build(&settings.pattern, settings.regex, settings.ignore_case).unwrap();
        assert_eq!(
            new_name("Screenshot 2024.png", &expression, &settings.replacement, None),
            "shot 2024.png"
        );
    }

    #[test]
    fn an_unknown_preset_lists_the_saved_ones() {
        let saved = presets(&options_from(
            r#"
            [[presets]]
            name = "screenshots"
            search = "a"

            [[presets]]
            name = "dates"
            search = "b"
            "#,
        ));
        assert!(find(&saved, "screenshots").is_some());
        assert!(find(&saved, "nope").is_none());
        let message = unknown_preset("nope", &saved);
        assert!(message.contains("screenshots, dates"), "{message}");
        let empty = unknown_preset("nope", &[]);
        assert!(empty.contains("no presets"), "{empty}");
    }
}
