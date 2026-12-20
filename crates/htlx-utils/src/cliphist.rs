//! Clipboard History: what was copied, kept on disk, and a picker over it.
//!
//! `htlx clipboard-history watch` runs `wl-paste --watch`, which starts
//! `htlx clipboard-history capture` each time a new selection appears. A
//! capture asks `wl-paste --list-types` what the clipboard offers and stores
//! the data in the history directory, with a JSON index beside it.
//!
//! `htlx clipboard-history pick` opens a launcher-style overlay over the
//! stored entries. Enter puts an entry back on the clipboard and sends the
//! paste keystroke; Ctrl+P pins an entry, which keeps it out of the rotation
//! the cap trims.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use htlx_core::paths;
use htlx_core::util;

use crate::clipboard;
use crate::run::fuzzy_score;
use crate::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Image,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    pub mime: String,
    pub bytes: u64,
    /// The one line the picker shows and searches.
    pub preview: String,
    pub pinned: bool,
    pub time: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Index {
    next: u64,
    entries: Vec<Entry>,
}

fn data_file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.data"))
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, data).with_context(|| format!("writing {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("securing {}", path.display()))?;
    Ok(())
}

/// The history on disk: `index.json` describes the entries, `<id>.data` holds
/// each entry's bytes.
pub struct Store {
    dir: PathBuf,
    index: Index,
}

impl Store {
    /// Open the history in `dir`, creating it if it is not there yet.
    pub fn open(dir: PathBuf) -> Result<Store> {
        paths::ensure_private_dir(&dir)?;
        let index: Index = std::fs::read_to_string(dir.join("index.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let count = index.entries.len();
        let mut store = Store { dir, index };
        // An entry whose data file is gone cannot be pasted, so it goes too;
        // a corrupt index repeating an id keeps only its first entry.
        let dir = &store.dir;
        let mut seen_ids = std::collections::HashSet::new();
        store.index.entries.retain(|entry| {
            data_file(dir, entry.id).exists() && seen_ids.insert(entry.id)
        });
        if store.index.entries.len() != count {
            let _ = store.save();
        }
        Ok(store)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.index.entries
    }

    pub fn data_path(&self, id: u64) -> PathBuf {
        data_file(&self.dir, id)
    }

    /// Record a copy and return the entry that now sits first. Empty data
    /// records nothing.
    pub fn add(
        &mut self,
        kind: Kind,
        mime: &str,
        data: &[u8],
        limit: usize,
    ) -> Result<Option<Entry>> {
        if data.is_empty() {
            return Ok(None);
        }

        // The same bytes copied again move back to the first place instead of
        // making a second entry; the pin goes with them.
        let mut existing = None;
        for (position, entry) in self.index.entries.iter().enumerate() {
            if entry.kind == kind
                && entry.mime == mime
                && entry.bytes == data.len() as u64
                && std::fs::read(self.data_path(entry.id))
                    .map(|stored| stored == data)
                    .unwrap_or(false)
            {
                existing = Some(position);
                break;
            }
        }

        let entry = match existing {
            Some(position) => {
                let mut entry = self.index.entries.remove(position);
                entry.preview = preview(kind, mime, data);
                entry.time = util::human_time();
                entry
            }
            None => {
                let id = self.index.next;
                self.index.next = self
                    .index
                    .next
                    .checked_add(1)
                    .context("clipboard history has run out of entry ids")?;
                write_private(&self.data_path(id), data)?;
                Entry {
                    id,
                    kind,
                    mime: mime.to_string(),
                    bytes: data.len() as u64,
                    preview: preview(kind, mime, data),
                    pinned: false,
                    time: util::human_time(),
                }
            }
        };
        self.index.entries.insert(0, entry);
        self.rotate(limit)?;
        self.save()?;
        Ok(self.index.entries.first().cloned())
    }

    /// Flip an entry's pin and return the new state, or `None` when the
    /// entry is not there any more.
    pub fn toggle_pin(&mut self, id: u64, limit: usize) -> Result<Option<bool>> {
        let Some(entry) = self.index.entries.iter_mut().find(|entry| entry.id == id) else {
            return Ok(None);
        };
        entry.pinned = !entry.pinned;
        let pinned = entry.pinned;
        // Unpinning puts an entry back in the rotation, where it may be the
        // oldest and fall out straight away.
        self.rotate(limit)?;
        self.save()?;
        Ok(Some(pinned))
    }

    /// Drop the oldest unpinned entries past `limit`, data files included.
    /// Pinned entries stay whatever the limit says.
    fn rotate(&mut self, limit: usize) -> Result<()> {
        let limit = limit.max(1);
        let mut unpinned = 0usize;
        let mut kept = Vec::with_capacity(self.index.entries.len());
        let mut dropped = Vec::new();
        for entry in self.index.entries.drain(..) {
            if entry.pinned {
                kept.push(entry);
            } else if unpinned < limit {
                unpinned += 1;
                kept.push(entry);
            } else {
                dropped.push(entry);
            }
        }
        self.index.entries = kept;
        for entry in dropped {
            let _ = std::fs::remove_file(self.data_path(entry.id));
        }
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_string(&self.index)?;
        // Written beside the index and renamed into place, so a reader never
        // sees half-written history.
        let temporary = self.dir.join("index.json.tmp");
        write_private(&temporary, text.as_bytes())?;
        let index = self.dir.join("index.json");
        std::fs::rename(&temporary, &index)
            .with_context(|| format!("replacing {}", index.display()))?;
        Ok(())
    }
}

/// The one line the picker shows and searches for an entry.
pub fn preview(kind: Kind, mime: &str, data: &[u8]) -> String {
    match kind {
        Kind::Text => {
            let text = String::from_utf8_lossy(data);
            // Collapse whitespace so a pasted block reads as one line, and
            // stop early so a huge copy is not walked at all.
            let words: Vec<&str> = text.split_whitespace().take(24).collect();
            let line = words.join(" ");
            if line.is_empty() {
                "(whitespace)".to_string()
            } else {
                util::truncate(&line, 80)
            }
        }
        Kind::Image => format!("{mime} · {}", format_size(data.len() as u64)),
    }
}

/// A byte count a person can read: `512 B`, `12.3 KB`, `1.2 MB`.
pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// What to keep from the types the clipboard offers: plain text first, then
/// an image, then any other text. `None` when nothing can be held.
pub fn choose_mime(types: &[String]) -> Option<(Kind, String)> {
    let plain = [
        "text/plain;charset=utf-8",
        "text/plain",
        "UTF8_STRING",
        "STRING",
    ];
    if let Some(mime) = plain
        .iter()
        .find_map(|wanted| types.iter().find(|mime| mime.as_str() == *wanted))
    {
        return Some((Kind::Text, mime.clone()));
    }
    if let Some(mime) = types
        .iter()
        .find(|mime| mime.as_str() == "image/png")
        .or_else(|| types.iter().find(|mime| mime.starts_with("image/")))
    {
        return Some((Kind::Image, mime.clone()));
    }
    if let Some(mime) = types.iter().find(|mime| mime.starts_with("text/")) {
        return Some((Kind::Text, mime.clone()));
    }
    None
}

/// The stored entries that match `query`, best first. An empty query keeps
/// the history's own order: newest first.
pub fn search(entries: &[Entry], query: &str) -> Vec<Entry> {
    let query = query.trim();
    if query.is_empty() {
        return entries.to_vec();
    }
    let mut scored: Vec<(i32, Entry)> = entries
        .iter()
        .filter_map(|entry| fuzzy_score(query, &entry.preview).map(|score| (score, entry.clone())))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, entry)| entry).collect()
}

/// The line under the picker's list: what is shown, and how it is driven.
fn status_text(shown: &[Entry], total: usize, query: &str) -> String {
    if total == 0 {
        return "No entries yet — run `htlx clipboard-history watch` while you copy.".to_string();
    }
    let count = if query.trim().is_empty() {
        format!("{total} entr{}", if total == 1 { "y" } else { "ies" })
    } else {
        format!("{} of {total} entries", shown.len())
    };
    format!("{count} · Enter pastes · Ctrl+P pins")
}

// ---------------------------------------------------------------- commands

pub enum Action {
    /// Open the picker over the history.
    Pick,
    /// Watch the clipboard and record every change.
    Watch,
    /// Record what is on the clipboard once. Started by `wl-paste --watch`.
    Capture,
}

pub fn run(ctx: &Ctx, action: Action) -> Result<()> {
    match action {
        Action::Pick => picker(ctx),
        Action::Watch => watch(),
        Action::Capture => capture(ctx),
    }
}

/// The cap on unpinned entries, from the module options.
fn limit(ctx: &Ctx) -> usize {
    ctx.module("clipboard-history")
        .i64_or("limit", 50)
        .clamp(1, 500) as usize
}

fn store_dir() -> PathBuf {
    paths::data_dir().join("clipboard-history")
}

fn watch() -> Result<()> {
    util::require_tool("wl-paste", "wl-clipboard")?;
    let executable = std::env::current_exe().context("finding the htlx binary")?;
    println!("Watching the clipboard; pick from it with `htlx clipboard-history pick`.");
    let status = Command::new("wl-paste")
        .arg("--watch")
        .arg(&executable)
        .args(["clipboard-history", "capture"])
        .status()
        .context("running wl-paste --watch")?;
    if !status.success() {
        bail!("wl-paste --watch exited with {status}");
    }
    Ok(())
}

fn capture(ctx: &Ctx) -> Result<()> {
    // The watch writes the selection to our stdin; read it so it is not left
    // waiting on a full pipe. The data is read again below, with its type.
    let mut discard = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut discard);

    if !util::which("wl-paste") {
        return Ok(());
    }
    let types: Vec<String> = util::run_allow_failure("wl-paste", &["--list-types"])
        .map(|text| {
            text.lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let Some((kind, mime)) = choose_mime(&types) else {
        return Ok(());
    };
    let data = read_clipboard(&mime)?;
    if data.is_empty() {
        return Ok(());
    }

    let mut store = Store::open(store_dir())?;
    if let Some(entry) = store.add(kind, &mime, &data, limit(ctx))? {
        println!("Stored {} ({})", entry.preview, format_size(entry.bytes));
    }
    Ok(())
}

/// The clipboard's data as `mime`, without the newline wl-paste adds to text.
fn read_clipboard(mime: &str) -> Result<Vec<u8>> {
    let mut command = Command::new("wl-paste");
    command.arg("--type").arg(mime);
    if mime.starts_with("text/") || matches!(mime, "UTF8_STRING" | "STRING") {
        command.arg("--no-newline");
    }
    let output = command.output().context("running wl-paste")?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    Ok(output.stdout)
}

/// Put an entry back on the clipboard, then send the paste keystroke.
fn paste_entry(store: &Store, id: u64) -> Result<()> {
    let Some(entry) = store.entries().iter().find(|entry| entry.id == id).cloned() else {
        bail!("that clipboard entry is gone");
    };
    // The clipboard is rewritten first: the paste sends whatever it holds at
    // that moment.
    clipboard::copy_file(&store.data_path(entry.id), &entry.mime)
        .context("putting the entry back on the clipboard")?;

    if util::which("wtype") {
        util::run("wtype", &["-M", "ctrl", "-k", "v", "-m", "ctrl"])
            .context("sending the paste shortcut with wtype")?;
    } else {
        println!(
            "Clipboard now holds the entry. Install `wtype` (package: wtype) to have \
             HTLX send the paste shortcut itself."
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- picker

fn row_for(entry: &Entry) -> gtk::Box {
    use gtk::prelude::*;

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(16);
    row.set_margin_end(16);

    let kind = gtk::Label::new(Some(match entry.kind {
        Kind::Text => "text",
        Kind::Image => "image",
    }));
    kind.set_width_chars(6);
    kind.add_css_class("dim-label");

    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::new(Some(&entry.preview));
    title.set_xalign(0.0);
    let subtitle = gtk::Label::new(Some(&format!(
        "{}{}",
        if entry.pinned { "pinned · " } else { "" },
        entry.time
    )));
    subtitle.set_xalign(0.0);
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);

    row.append(&kind);
    row.append(&text);
    row
}

fn picker(ctx: &Ctx) -> Result<()> {
    use gtk::prelude::*;

    let limit = limit(ctx);
    let store = Rc::new(RefCell::new(Store::open(store_dir())?));

    gtk::init().context("GTK could not open a display")?;
    let shot = ctx
        .hypr()
        .ok()
        .and_then(|hypr| hypr.focused_monitor().ok())
        .and_then(|monitor| crate::capture::capture_monitor(&monitor).ok());
    let (window, card) = crate::overlay::popup(
        "HTLX Clipboard History",
        "htlx-clipboard-history",
        shot.as_ref().map(|shot| shot.path.as_path()),
        720,
        460,
    );
    drop(shot);

    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let query = gtk::Entry::builder()
        .placeholder_text("Search the clipboard history")
        .margin_top(14)
        .margin_bottom(10)
        .margin_start(16)
        .margin_end(16)
        .build();
    container.append(&query);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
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

    let results: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(Vec::new()));

    let refresh = {
        let list = list.clone();
        let results = results.clone();
        let status = status.clone();
        let store = store.clone();
        Rc::new(move |text: &str| {
            while let Some(row) = list.row_at_index(0) {
                list.remove(&row);
            }
            let entries = search(store.borrow().entries(), text);
            *results.borrow_mut() = entries.clone();
            for entry in &entries {
                list.append(&row_for(entry));
            }
            if let Some(first) = list.row_at_index(0) {
                list.select_row(Some(&first));
            }
            let total = store.borrow().entries().len();
            status.set_text(&status_text(&entries, total, text));
        })
    };

    let chosen: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
    // Capture phase, so Return and the arrows reach this before the search entry.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let list = list.clone();
        let results = results.clone();
        let window = window.clone();
        let chosen = chosen.clone();
        let query = query.clone();
        let refresh = refresh.clone();
        let store = store.clone();
        keys.connect_key_pressed(move |_, keyval, _, state| {
            let name = keyval.name().map(|n| n.to_string()).unwrap_or_default();
            let control = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            match name.as_str() {
                "Escape" => {
                    window.close();
                    return gtk::glib::Propagation::Stop;
                }
                "Down" | "Up" => {
                    let current = list
                        .selected_row()
                        .map(|row| row.index())
                        .unwrap_or(-1);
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
                "Return" => {
                    let index = list
                        .selected_row()
                        .map(|row| row.index())
                        .unwrap_or(0);
                    if let Some(entry) = results.borrow().get(index as usize) {
                        chosen.set(Some(entry.id));
                    }
                    window.close();
                    return gtk::glib::Propagation::Stop;
                }
                "p" | "P" if control => {
                    let index = list
                        .selected_row()
                        .map(|row| row.index())
                        .unwrap_or(0);
                    let id = results.borrow().get(index as usize).map(|entry| entry.id);
                    if let Some(id) = id {
                        let _ = store.borrow_mut().toggle_pin(id, limit);
                        refresh(&query.text());
                        // Stay on the entry that was just pinned.
                        let position = results
                            .borrow()
                            .iter()
                            .position(|entry| entry.id == id);
                        if let Some(position) = position {
                            if let Some(row) = list.row_at_index(position as i32) {
                                list.select_row(Some(&row));
                            }
                        }
                    }
                    return gtk::glib::Propagation::Stop;
                }
                _ => {}
            }
            gtk::glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);

    list.set_activate_on_single_click(true);
    {
        let results = results.clone();
        let window = window.clone();
        let chosen = chosen.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(entry) = results.borrow().get(row.index() as usize) {
                chosen.set(Some(entry.id));
            }
            window.close();
        });
    }

    {
        let refresh = refresh.clone();
        query.connect_changed(move |entry| refresh(&entry.text()));
    }

    refresh("");
    window.present();
    query.grab_focus();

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

    if let Some(id) = chosen.get() {
        // Let the compositor give focus back to the window the user was in
        // before the paste keystroke lands.
        std::thread::sleep(std::time::Duration::from_millis(120));
        let store = store.borrow();
        paste_entry(&store, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("htlx-cliphist-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn plain_text_is_chosen_first_then_an_image_then_other_text() {
        assert_eq!(
            choose_mime(&types(&["text/html", "text/plain", "image/png"])),
            Some((Kind::Text, "text/plain".to_string()))
        );
        assert_eq!(
            choose_mime(&types(&["text/html", "image/png"])),
            Some((Kind::Image, "image/png".to_string()))
        );
        assert_eq!(
            choose_mime(&types(&["application/octet-stream", "text/html"])),
            Some((Kind::Text, "text/html".to_string()))
        );
        assert_eq!(choose_mime(&types(&["application/x-foo"])), None);
        assert_eq!(choose_mime(&[]), None);
    }

    #[test]
    fn previews_fit_on_one_line_and_images_name_their_size() {
        assert_eq!(
            preview(Kind::Text, "text/plain", b"  hello\n\n  world  "),
            "hello world"
        );
        assert_eq!(
            preview(Kind::Text, "text/plain", b"   \n\t "),
            "(whitespace)"
        );
        let long = "x".repeat(200);
        let line = preview(Kind::Text, "text/plain", long.as_bytes());
        assert!(line.chars().count() <= 80, "{line}");
        assert!(line.ends_with('…'));

        assert_eq!(
            preview(Kind::Image, "image/png", &vec![0u8; 2048]),
            "image/png · 2.0 KB"
        );
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn text_and_image_entries_are_stored_on_disk_and_read_back() {
        let dir = temp_dir("store");
        let mut store = Store::open(dir.clone()).unwrap();
        let text = store
            .add(Kind::Text, "text/plain", b"hello world", 50)
            .unwrap()
            .unwrap();
        assert_eq!(text.kind, Kind::Text);
        assert_eq!(text.preview, "hello world");
        assert_eq!(text.bytes, 11);
        assert_eq!(
            std::fs::read(store.data_path(text.id)).unwrap(),
            b"hello world"
        );

        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let image = store
            .add(Kind::Image, "image/png", &png, 50)
            .unwrap()
            .unwrap();
        assert_eq!(image.kind, Kind::Image);
        assert!(image.preview.starts_with("image/png"), "{}", image.preview);
        assert_eq!(std::fs::read(store.data_path(image.id)).unwrap(), png);

        // Newest first, and the history is still there after a restart.
        assert_eq!(store.entries().len(), 2);
        assert_eq!(store.entries()[0].id, image.id);
        let reopened = Store::open(dir.clone()).unwrap();
        assert_eq!(reopened.entries(), store.entries());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_data_records_nothing() {
        let dir = temp_dir("empty");
        let mut store = Store::open(dir.clone()).unwrap();
        assert_eq!(store.add(Kind::Text, "text/plain", b"", 50).unwrap(), None);
        assert!(store.entries().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cap_drops_the_oldest_unpinned_entries_from_disk() {
        let dir = temp_dir("cap");
        let mut store = Store::open(dir.clone()).unwrap();
        let first = store
            .add(Kind::Text, "text/plain", b"one", 2)
            .unwrap()
            .unwrap();
        store.add(Kind::Text, "text/plain", b"two", 2).unwrap();
        store.add(Kind::Text, "text/plain", b"three", 2).unwrap();
        let ids: Vec<u64> = store.entries().iter().map(|entry| entry.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(!ids.contains(&first.id));
        assert!(
            !store.data_path(first.id).exists(),
            "the dropped entry's file goes too"
        );
        assert!(store.data_path(ids[0]).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinning_keeps_an_entry_out_of_the_rotation() {
        let dir = temp_dir("pin");
        let mut store = Store::open(dir.clone()).unwrap();
        let pinned = store
            .add(Kind::Text, "text/plain", b"keep me", 2)
            .unwrap()
            .unwrap();
        assert_eq!(store.toggle_pin(pinned.id, 2).unwrap(), Some(true));
        store.add(Kind::Text, "text/plain", b"two", 2).unwrap();
        store.add(Kind::Text, "text/plain", b"three", 2).unwrap();
        // Two unpinned entries and the pinned one: over the cap, kept anyway.
        let ids: Vec<u64> = store.entries().iter().map(|entry| entry.id).collect();
        assert_eq!(ids.len(), 3, "{ids:?}");
        assert!(ids.contains(&pinned.id));
        assert!(store.data_path(pinned.id).exists());

        // Unpinning puts it back in the rotation, where it is the oldest.
        assert_eq!(store.toggle_pin(pinned.id, 2).unwrap(), Some(false));
        let ids: Vec<u64> = store.entries().iter().map(|entry| entry.id).collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(!ids.contains(&pinned.id));
        assert_eq!(store.toggle_pin(9999, 2).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_bytes_copied_again_move_to_the_first_place() {
        let dir = temp_dir("dedupe");
        let mut store = Store::open(dir.clone()).unwrap();
        let first = store
            .add(Kind::Text, "text/plain", b"same", 50)
            .unwrap()
            .unwrap();
        store.add(Kind::Text, "text/plain", b"other", 50).unwrap();
        let again = store
            .add(Kind::Text, "text/plain", b"same", 50)
            .unwrap()
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(store.entries().len(), 2, "no second copy");
        assert_eq!(store.entries()[0].id, first.id, "back at the front");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_ranks_matches_and_an_empty_query_keeps_the_order() {
        let dir = temp_dir("search");
        let mut store = Store::open(dir.clone()).unwrap();
        for text in ["ls -la", "git status", "cargo build"] {
            store
                .add(Kind::Text, "text/plain", text.as_bytes(), 50)
                .unwrap();
        }
        let entries = store.entries().to_vec();
        let all = search(&entries, "");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].preview, "cargo build", "newest first");
        let found = search(&entries, "git");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].preview, "git status");
        assert!(search(&entries, "zzz").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_status_line_says_how_to_drive_the_picker() {
        let dir = temp_dir("status");
        let mut store = Store::open(dir.clone()).unwrap();
        assert!(status_text(&[], 0, "").contains("clipboard-history watch"));
        store.add(Kind::Text, "text/plain", b"hello", 50).unwrap();
        let entries = store.entries().to_vec();
        let line = status_text(&entries, 1, "");
        assert!(line.contains("1 entry "), "{line}");
        assert!(line.contains("Ctrl+P pins"), "{line}");
        let line = status_text(&entries[..1], 1, "hel");
        assert!(line.contains("1 of 1 entries"), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
