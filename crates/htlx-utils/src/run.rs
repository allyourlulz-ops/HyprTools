//! HTLX Run: the launcher.
//!
//! One entry field over ranked results from applications, open windows, files,
//! a calculator and shell commands. Prefixes switch mode: `=` or a bare
//! expression, `>` for a shell command, `:` for a Hyprland dispatcher.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};

use htlx_core::util;
use htlx_hypr::Window;

use crate::Ctx;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    App,
    Window,
    File,
    Calc,
    Command,
    Module,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub subtitle: String,
    pub kind: Kind,
    /// What to run or open when chosen.
    pub payload: String,
}

impl Hit {
    fn new(kind: Kind, title: impl Into<String>, subtitle: impl Into<String>, payload: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            kind,
            payload: payload.into(),
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self.kind {
            Kind::App => "app",
            Kind::Window => "window",
            Kind::File => "file",
            Kind::Calc => "=",
            Kind::Command => ">",
            Kind::Module => "htlx",
        }
    }
}

/// Subsequence match with rewards for prefix, word starts and runs.
/// Higher is better; `None` means the query does not match at all.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let query: Vec<char> = query.to_lowercase().chars().collect();
    let haystack: Vec<char> = text.to_lowercase().chars().collect();
    if haystack.is_empty() {
        return None;
    }

    let mut score = 0i32;
    let mut hay_index = 0usize;
    let mut previous_match: Option<usize> = None;
    let mut matched = 0usize;

    for needle in &query {
        let mut found = None;
        while hay_index < haystack.len() {
            if haystack[hay_index] == *needle {
                found = Some(hay_index);
                break;
            }
            hay_index += 1;
        }
        let Some(position) = found else {
            return None;
        };
        score += 10;
        if position == 0 {
            score += 30;
        } else if matches!(haystack[position - 1], ' ' | '-' | '_' | '.' | '/') {
            score += 20;
        }
        if previous_match.map(|previous| previous + 1 == position).unwrap_or(false) {
            score += 15;
        }
        previous_match = Some(position);
        matched += 1;
        hay_index = position + 1;
    }

    // Prefer shorter targets when the match is equally good.
    score -= (haystack.len() as i32 - query.len() as i32).min(20);
    (matched == query.len()).then_some(score)
}

/// A tiny arithmetic evaluator: `+ - * / % ^`, parentheses, decimals.
pub fn eval_expr(input: &str) -> Option<f64> {
    if input.len() > MAX_EXPR_LEN {
        return None;
    }
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() || !cleaned.chars().all(|c| c.is_ascii_digit() || "+-*/%^().".contains(c)) {
        return None;
    }
    let mut parser = ExprParser::new(&cleaned);
    let value = parser.expression(0)?;
    if !parser.done() || !value.is_finite() {
        return None;
    }
    Some(value)
}

/// Longest expression evaluated, so typing cannot turn into unbounded work.
const MAX_EXPR_LEN: usize = 4096;
/// Deepest recursion through parentheses, unary signs or powers.
const MAX_EXPR_DEPTH: usize = 64;

struct ExprParser<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> ExprParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            input: text.as_bytes(),
            position: 0,
        }
    }

    fn done(&self) -> bool {
        self.position >= self.input.len()
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn expression(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut value = self.term(depth)?;
        loop {
            if self.eat(b'+') {
                value += self.term(depth + 1)?;
            } else if self.eat(b'-') {
                value -= self.term(depth + 1)?;
            } else {
                return Some(value);
            }
        }
    }

    fn term(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut value = self.power(depth)?;
        loop {
            if self.eat(b'*') {
                value *= self.power(depth + 1)?;
            } else if self.eat(b'/') {
                let divisor = self.power(depth + 1)?;
                if divisor == 0.0 {
                    return None;
                }
                value /= divisor;
            } else if self.eat(b'%') {
                let divisor = self.power(depth + 1)?;
                if divisor == 0.0 {
                    return None;
                }
                value %= divisor;
            } else {
                return Some(value);
            }
        }
    }

    fn power(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let base = self.unary(depth)?;
        if self.eat(b'^') {
            // Right associative, unlike the other operators.
            let exponent = self.power(depth + 1)?;
            return Some(base.powf(exponent));
        }
        Some(base)
    }

    fn unary(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        if self.eat(b'-') {
            return Some(-self.unary(depth + 1)?);
        }
        if self.eat(b'+') {
            return self.unary(depth + 1);
        }
        self.primary(depth)
    }

    fn primary(&mut self, depth: usize) -> Option<f64> {
        if self.eat(b'(') {
            let value = self.expression(depth + 1)?;
            return self.eat(b')').then_some(value);
        }
        let start = self.position;
        while matches!(self.peek(), Some(byte) if byte.is_ascii_digit() || byte == b'.') {
            self.position += 1;
        }
        if start == self.position {
            return None;
        }
        std::str::from_utf8(&self.input[start..self.position])
            .ok()?
            .parse()
            .ok()
    }
}

fn format_number(value: f64) -> String {
    if value.fract().abs() < 1e-10 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Desktop entries from the XDG data directories.
pub fn applications() -> Vec<Hit> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".local/share/applications"));
    }
    for dir in std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string())
        .split(':')
    {
        roots.push(PathBuf::from(dir).join("applications"));
    }

    let mut hits = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(hit) = desktop_hit(&text) {
                // First root wins: user entries shadow system ones.
                if !hits.iter().any(|existing: &Hit| existing.title == hit.title) {
                    hits.push(hit);
                }
            }
        }
    }
    hits
}

fn desktop_hit(text: &str) -> Option<Hit> {
    let mut name = None;
    let mut exec = None;
    let mut comment = None;
    let mut hidden = false;
    let mut terminal = false;
    let mut try_exec = None;
    let mut kind = None;
    let mut in_entry = false;

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Name" => name = Some(value.trim().to_string()),
            "Exec" => exec = Some(value.trim().to_string()),
            "Comment" => comment = Some(value.trim().to_string()),
            "Terminal" if value.trim().eq_ignore_ascii_case("true") => terminal = true,
            "TryExec" => try_exec = Some(value.trim().to_string()),
            "Type" => kind = Some(value.trim().to_string()),
            "NoDisplay" if value.trim().eq_ignore_ascii_case("true") => hidden = true,
            "Hidden" if value.trim().eq_ignore_ascii_case("true") => hidden = true,
            _ => {}
        }
    }

    // Links and directories have no Exec to run, and an entry whose TryExec
    // binary is missing belongs to an uninstalled program.
    if hidden || kind.as_deref().is_some_and(|kind| kind != "Application") {
        return None;
    }
    if let Some(binary) = try_exec {
        if !binary_exists(&binary) {
            return None;
        }
    }
    let name = name?;
    let exec = exec?;
    let mut command = strip_field_codes(&exec);
    if terminal {
        // Terminal=true programs (htop, nvim) need a terminal around them, or
        // they start with no window and exit at once.
        command = format!("{} {}", terminal_prefix(), command);
    }
    Some(Hit::new(
        Kind::App,
        name,
        comment.unwrap_or_else(|| exec.clone()),
        command,
    ))
}

fn binary_exists(binary: &str) -> bool {
    if binary.contains('/') {
        return std::path::Path::new(binary).exists();
    }
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(binary).is_file()))
        .unwrap_or(false)
}

/// The command that runs a program in a terminal: `$TERMINAL -e`, else the
/// first of the usual terminals that is installed (xdg-terminal-exec takes the
/// command directly).
fn terminal_prefix() -> String {
    if let Ok(terminal) = std::env::var("TERMINAL") {
        if !terminal.trim().is_empty() {
            return format!("{} -e", terminal.trim());
        }
    }
    if binary_exists("xdg-terminal-exec") {
        return "xdg-terminal-exec".to_string();
    }
    for terminal in ["kitty", "alacritty", "foot", "ghostty", "wezterm", "konsole", "gnome-terminal"] {
        if binary_exists(terminal) {
            return match terminal {
                "gnome-terminal" => "gnome-terminal --".to_string(),
                "wezterm" => "wezterm start --".to_string(),
                _ => format!("{terminal} -e"),
            };
        }
    }
    "xterm -e".to_string()
}

/// `kitty -e nvim %F` → `kitty -e nvim`
pub fn strip_field_codes(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|word| !(word.starts_with('%') && word.len() == 2))
        .collect::<Vec<_>>()
        .join(" ")
}

fn window_hits(windows: &[Window]) -> Vec<Hit> {
    windows
        .iter()
        .map(|window| {
            Hit::new(
                Kind::Window,
                window.title.clone(),
                window.app().to_string(),
                window.address.clone(),
            )
        })
        .collect()
}

fn file_hits(query: &str) -> Vec<Hit> {
    if query.chars().count() < 2 {
        return Vec::new();
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    if util::which("fd") {
        let output = std::process::Command::new("fd")
            .args([
                "--max-results",
                "24",
                "--type",
                "f",
                "--hidden",
                "--exclude",
                ".git",
                "--exclude",
                "node_modules",
                "--exclude",
                ".cache",
                query,
            ])
            .arg(&home)
            .output();
        if let Ok(output) = output {
            return String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let path = PathBuf::from(line);
                    Hit::new(
                        Kind::File,
                        path.file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| line.to_string()),
                        line.to_string(),
                        line.to_string(),
                    )
                })
                .collect();
        }
    }

    // Fallback: a bounded walk. Slow-ish, so only when nothing else ranked.
    let mut hits = Vec::new();
    let lowered = query.to_lowercase();
    for entry in walkdir::WalkDir::new(&home)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !name.starts_with('.') && name != "node_modules" && name != "target"
        })
        .filter_map(|entry| entry.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.to_lowercase().contains(&lowered) {
            hits.push(Hit::new(
                Kind::File,
                name,
                entry.path().display().to_string(),
                entry.path().display().to_string(),
            ));
            if hits.len() >= 24 {
                break;
            }
        }
    }
    hits
}

/// Ranked results for a query.
pub fn search(ctx: &Ctx, query: &str) -> Vec<Hit> {
    let query = query.trim();
    let mut hits = Vec::new();

    if query.is_empty() {
        // Empty query: the most useful thing is what is already open.
        if let Ok(hypr) = ctx.hypr() {
            if let Ok(windows) = hypr.clients() {
                hits.extend(window_hits(&windows));
            }
        }
        let apps = applications();
        hits.extend(apps.into_iter().take(8));
        return hits;
    }

    // Calculator.
    if let Some(value) = eval_expr(query.trim_start_matches('=')) {
        hits.push(Hit::new(
            Kind::Calc,
            format_number(value),
            format!("{query} · copy the result"),
            format_number(value),
        ));
    }

    // Prefix commands.
    if let Some(command) = query.strip_prefix('>') {
        let command = command.trim();
        if !command.is_empty() {
            hits.push(Hit::new(
                Kind::Command,
                command,
                "run in a shell",
                command.to_string(),
            ));
        }
        return hits;
    }
    if let Some(dispatcher) = query.strip_prefix(':') {
        let dispatcher = dispatcher.trim();
        if !dispatcher.is_empty() {
            hits.push(Hit::new(
                Kind::Module,
                format!("hyprctl dispatch {dispatcher}"),
                "Hyprland dispatcher",
                dispatcher.to_string(),
            ));
        }
        return hits;
    }

    // Applications and windows, ranked together.
    let mut scored: Vec<(i32, Hit)> = Vec::new();
    for hit in applications() {
        if let Some(score) = fuzzy_score(query, &hit.title).or_else(|| fuzzy_score(query, &hit.subtitle)) {
            scored.push((score + 40, hit));
        }
    }
    if let Ok(hypr) = ctx.hypr() {
        if let Ok(windows) = hypr.clients() {
            for hit in window_hits(&windows) {
                if let Some(score) = fuzzy_score(query, &hit.title).or_else(|| fuzzy_score(query, &hit.subtitle)) {
                    scored.push((score + 20, hit));
                }
            }
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    hits.extend(scored.into_iter().map(|(_, hit)| hit));

    hits.extend(file_hits(query));
    hits.truncate(60);
    hits
}

/// Act on the chosen result.
pub fn activate(ctx: &Ctx, hit: &Hit) -> Result<()> {
    match hit.kind {
        Kind::App | Kind::Command => {
            util::spawn("sh", &["-c", &hit.payload])?;
            Ok(())
        }
        Kind::File => {
            if util::which("xdg-open") {
                util::spawn("xdg-open", &[&hit.payload])?;
            } else if util::which("gio") {
                util::spawn("gio", &["open", &hit.payload])?;
            } else {
                bail!("cannot open files: install xdg-utils (xdg-open) or glib2 (gio)");
            }
            Ok(())
        }
        Kind::Window => {
            ctx.hypr()?
                .dispatch(&format!("focuswindow address:{}", hit.payload))?;
            Ok(())
        }
        Kind::Module => {
            ctx.hypr()?.dispatch(&hit.payload)?;
            Ok(())
        }
        Kind::Calc => {
            crate::clipboard::copy(&hit.payload)?;
            Ok(())
        }
    }
}

pub struct Options {
    pub query: Option<String>,
    /// Print results instead of showing the window, for scripting and tests.
    pub stdout: bool,
    pub limit: usize,
}

pub fn run(ctx: &Ctx, options: Options) -> Result<()> {
    if let Some(query) = &options.query {
        if options.stdout {
            for hit in search(ctx, query).into_iter().take(options.limit) {
                println!("[{:>6}] {:<48} {}", hit.glyph(), hit.title, hit.subtitle);
            }
            return Ok(());
        }
    } else if options.stdout {
        bail!("--stdout needs a query");
    }

    launcher(ctx, options.query.unwrap_or_default())
}

fn launcher(ctx: &Ctx, initial: String) -> Result<()> {
    use gtk::prelude::*;

    gtk::init().context("GTK could not open a display")?;
    // A frozen copy of the screen behind the panel, as the other overlays do;
    // without Hyprland (or grim) the panel sits on a plain background.
    let shot = ctx
        .hypr()
        .ok()
        .and_then(|hypr| hypr.focused_monitor().ok())
        .and_then(|monitor| crate::capture::capture_monitor(&monitor).ok());
    let (window, card) = crate::overlay::popup(
        "HTLX Run",
        "htlx-run",
        shot.as_ref().map(|shot| shot.path.as_path()),
        720,
        460,
    );
    drop(shot);

    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let entry = gtk::Entry::builder()
        .placeholder_text("Search applications, windows, files, = 2+2, > command")
        .margin_top(14)
        .margin_bottom(10)
        .margin_start(16)
        .margin_end(16)
        .build();
    entry.set_text(&initial);
    container.append(&entry);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(true);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&list));
    scroller.set_vexpand(true);
    container.append(&scroller);

    let status = gtk::Label::new(Some(""));
    status.set_xalign(0.0);
    status.set_margin_top(6);
    status.set_margin_bottom(8);
    status.set_margin_start(16);
    status.set_margin_end(16);
    status.add_css_class("dim-label");
    container.append(&status);

    container.set_vexpand(true);
    card.append(&container);

    let results: std::rc::Rc<std::cell::RefCell<Vec<Hit>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));

    let refresh = {
        let list = list.clone();
        let results = results.clone();
        let status = status.clone();
        let ctx = ctx.clone();
        std::rc::Rc::new(move |query: &str| {
            while let Some(row) = list.row_at_index(0) {
                list.remove(&row);
            }
            let hits = search(&ctx, query);
            *results.borrow_mut() = hits.clone();
            for hit in &hits {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row.set_margin_top(6);
                row.set_margin_bottom(6);
                row.set_margin_start(16);
                row.set_margin_end(16);
                let glyph = gtk::Label::new(Some(hit.glyph()));
                glyph.set_width_chars(6);
                glyph.add_css_class("dim-label");
                let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let title = gtk::Label::new(Some(&hit.title));
                title.set_xalign(0.0);
                let subtitle = gtk::Label::new(Some(&hit.subtitle));
                subtitle.set_xalign(0.0);
                subtitle.add_css_class("dim-label");
                text.append(&title);
                text.append(&subtitle);
                row.append(&glyph);
                row.append(&text);
                list.append(&row);
            }
            if let Some(first) = list.row_at_index(0) {
                list.select_row(Some(&first));
            }
            status.set_text(&format!("{} result(s)", hits.len()));
        })
    };

    {
        let refresh = refresh.clone();
        entry.connect_changed(move |entry| refresh(&entry.text()));
    }

    let chosen = std::rc::Rc::new(std::cell::Cell::new(false));
    // Capture phase: GtkEntry handles Return and the arrow keys itself, so a
    // bubbling controller on the window would never see them.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let select_list = list.clone();
        let results_for_run = results.clone();
        let status_for_run = status.clone();
        let window_for_run = window.clone();
        let chosen = chosen.clone();
        let ctx = ctx.clone();
        let run_selected = std::rc::Rc::new(move |explicit: Option<i32>| {
            let index = explicit
                .or_else(|| select_list.selected_row().map(|row| row.index()))
                .unwrap_or(0);
            let hit = results_for_run
                .borrow()
                .get(index.max(0) as usize)
                .cloned();
            let Some(hit) = hit else {
                return;
            };
            match activate(&ctx, &hit) {
                Ok(()) => {
                    chosen.set(true);
                    window_for_run.close();
                }
                Err(err) => {
                    status_for_run.set_text(&format!("Could not open {}: {err}", hit.title));
                }
            }
        });

        {
            let run_selected = run_selected.clone();
            entry.connect_activate(move |_| run_selected(None));
        }
        {
            let run_selected = run_selected.clone();
            list.connect_row_activated(move |_, row| run_selected(Some(row.index())));
        }

        let list = list.clone();
        let results = results.clone();
        let window = window.clone();
        let run_selected = run_selected.clone();
        keys.connect_key_pressed(move |_, keyval, _code, _state| {
            let name = keyval.name().map(|n| n.to_string()).unwrap_or_default();
            match name.as_str() {
                "Escape" => {
                    window.close();
                    return gtk::glib::Propagation::Stop;
                }
                "Down" | "Up" => {
                    let current = list.selected_row().map(|row| row.index()).unwrap_or(-1);
                    let count = results.borrow().len() as i32;
                    if count == 0 {
                        return gtk::glib::Propagation::Stop;
                    }
                    let next = if name == "Down" {
                        (current + 1).min(count - 1)
                    } else {
                        (current - 1).max(0)
                    };
                    if let Some(row) = list.row_at_index(next) {
                        list.select_row(Some(&row));
                    }
                    return gtk::glib::Propagation::Stop;
                }
                "Return" | "KP_Enter" => {
                    run_selected(None);
                    return gtk::glib::Propagation::Stop;
                }
                _ => {}
            }
            gtk::glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);

    refresh(&initial);
    window.present();
    entry.grab_focus();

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
    let _ = chosen.get();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matching_prefers_prefixes_and_runs() {
        let prefix = fuzzy_score("fi", "Firefox").unwrap();
        let middle = fuzzy_score("fi", "Config Inspector").unwrap();
        assert!(prefix > middle, "{prefix} vs {middle}");
        assert!(fuzzy_score("xyz", "Firefox").is_none());
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn fuzzy_matching_is_case_insensitive_and_handles_word_starts() {
        assert!(fuzzy_score("term", "Terminal").is_some());
        assert!(fuzzy_score("gw", "GNOME Web").is_some());
        assert!(fuzzy_score("zz", "GNOME Web").is_none());
    }

    #[test]
    fn calculator_handles_precedence_and_parentheses() {
        assert_eq!(eval_expr("2+2"), Some(4.0));
        assert_eq!(eval_expr("2+3*4"), Some(14.0));
        assert_eq!(eval_expr("(2+3)*4"), Some(20.0));
        assert_eq!(eval_expr("10/4"), Some(2.5));
        assert_eq!(eval_expr("2^3^2"), Some(512.0), "exponent is right associative");
        assert_eq!(eval_expr("-3+1"), Some(-2.0));
        assert_eq!(eval_expr("7%4"), Some(3.0));
        assert_eq!(eval_expr("7/0"), None);
        assert_eq!(eval_expr("hello"), None);
        assert_eq!(eval_expr("(2+2"), None);
        assert_eq!(eval_expr("2 2"), Some(22.0), "whitespace is stripped");
    }

    #[test]
    fn calculator_bounds_depth_size_and_non_finite_results() {
        let deep = format!("{}1{}", "(".repeat(500), ")".repeat(500));
        assert_eq!(eval_expr(&deep), None, "deep nesting is refused, not a stack overflow");
        let deep_unary = format!("{}1", "+".repeat(500));
        assert_eq!(eval_expr(&deep_unary), None);
        let long = format!("1{}", "+1".repeat(3000));
        assert_eq!(eval_expr(&long), None, "long expressions are refused");
        assert_eq!(eval_expr("2^1024"), None, "overflow to infinity is refused");
    }

    #[test]
    fn numbers_print_without_trailing_zeros() {
        assert_eq!(format_number(4.0), "4");
        assert_eq!(format_number(2.5), "2.5");
        assert_eq!(format_number(1.0 / 3.0), "0.333333");
    }

    #[test]
    fn desktop_field_codes_are_stripped() {
        assert_eq!(strip_field_codes("firefox %u"), "firefox");
        assert_eq!(
            strip_field_codes("kitty -e nvim %F --wait"),
            "kitty -e nvim --wait"
        );
        assert_eq!(strip_field_codes("app %flag"), "app %flag");
    }

    #[test]
    fn desktop_entries_are_parsed_and_hidden_ones_skipped() {
        let entry = "\
[Desktop Entry]
Name=Files
Comment=Browse your files
Exec=nautilus --new-window %U
Type=Application
";
        let hit = desktop_hit(entry).unwrap();
        assert_eq!(hit.title, "Files");
        assert_eq!(hit.subtitle, "Browse your files");
        assert_eq!(hit.payload, "nautilus --new-window");

        let hidden = entry.replace("Type=Application", "NoDisplay=true");
        assert!(desktop_hit(&hidden).is_none());

        // A key from another group must not be picked up.
        let tricky = "[Desktop Action new]\nName=Wrong\n[Desktop Entry]\nName=Right\nExec=right\n";
        assert_eq!(desktop_hit(tricky).unwrap().title, "Right");
    }

    #[test]
    fn terminal_entries_are_wrapped_and_links_skipped() {
        let hit = desktop_hit("[Desktop Entry]\nType=Application\nName=Top\nExec=htop\nTerminal=true\n").unwrap();
        assert!(hit.payload.ends_with(" htop"), "{}", hit.payload);
        assert_ne!(hit.payload, "htop");
        assert!(desktop_hit("[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n").is_none());
        assert!(desktop_hit("[Desktop Entry]\nName=Gone\nExec=gone\nTryExec=/no/such/binary\n").is_none());
    }

    #[test]
    fn calculator_hits_come_first() {
        let ctx = Ctx::load();
        let hits = search(&ctx, "2+2");
        assert!(hits.iter().any(|hit| hit.kind == Kind::Calc), "{hits:?}");
        assert_eq!(hits[0].title, "4");
    }

    #[test]
    fn shell_prefix_becomes_a_command_hit() {
        let ctx = Ctx::load();
        let hits = search(&ctx, "> echo hi");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, Kind::Command);
        assert_eq!(hits[0].payload, "echo hi");
    }

    #[test]
    fn dispatcher_prefix_becomes_a_hyprland_hit() {
        let ctx = Ctx::load();
        let hits = search(&ctx, ":fullscreen");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, Kind::Module);
        assert_eq!(hits[0].payload, "fullscreen");
    }
}
