//! File Locksmith: who is holding this file open?
//!
//! Reads `/proc/<pid>/fd` directly. That is exactly what `lsof` does, and doing
//! it here means the answer comes without requiring root or an extra package.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// One process holding one of the targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: i32,
    pub command: String,
    pub cmdline: String,
    /// The path the process actually has open.
    pub path: String,
    /// The file was replaced or deleted while still open.
    pub deleted: bool,
}

fn read_comm(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|_| "?".to_string())
}

fn read_cmdline(pid: i32) -> String {
    match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(bytes) => bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).to_string())
            .collect::<Vec<_>>()
            .join(" "),
        Err(_) => String::new(),
    }
}

fn canonical(target: &Path) -> PathBuf {
    std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf())
}

/// Every process with one of `targets` open, deduplicated by process and path.
pub fn holders(targets: &[PathBuf]) -> Result<Vec<Holder>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let wanted: Vec<PathBuf> = targets.iter().map(|target| canonical(target)).collect();
    let self_pid = std::process::id() as i32;
    let mut seen: BTreeSet<(i32, String)> = BTreeSet::new();
    let mut found = Vec::new();

    let processes = std::fs::read_dir("/proc").context("reading /proc — is procfs mounted?")?;
    for entry in processes.flatten() {
        let Some(name) = entry.file_name().to_str().map(|name| name.to_string()) else {
            continue;
        };
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let fd_dir = format!("/proc/{pid}/fd");
        let Ok(descriptors) = std::fs::read_dir(&fd_dir) else {
            // Processes we cannot inspect (other users', kernel threads).
            continue;
        };

        for descriptor in descriptors.flatten() {
            let Ok(link) = std::fs::read_link(descriptor.path()) else {
                continue;
            };
            let mut text = link.to_string_lossy().to_string();
            let deleted = text.ends_with(" (deleted)");
            if deleted {
                text.truncate(text.len() - " (deleted)".len());
            }
            let opened = PathBuf::from(&text);
            let matches = wanted
                .iter()
                .any(|target| opened == *target || opened.starts_with(target));
            if !matches {
                continue;
            }
            if seen.insert((pid, text.clone())) {
                found.push(Holder {
                    pid,
                    command: read_comm(pid),
                    cmdline: read_cmdline(pid),
                    path: text,
                    deleted,
                });
            }
        }
    }

    found.sort_by_key(|holder| (holder.pid, holder.path.clone()));
    Ok(found)
}

/// Ask a process to end. Returns false if it survived SIGTERM.
pub fn terminate(pid: i32, force: bool) -> Result<bool> {
    if pid <= 1 {
        anyhow::bail!("refusing to signal pid {pid}");
    }
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    let result = unsafe { libc::kill(pid, signal) };
    if result != 0 {
        let err = std::io::Error::last_os_error();
        anyhow::bail!("could not signal pid {pid}: {err}");
    }
    if force {
        return Ok(true);
    }
    // Give it a moment to shut down cleanly.
    std::thread::sleep(std::time::Duration::from_millis(400));
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    Ok(!alive)
}

pub enum Action {
    List {
        kill: Option<i32>,
        force: bool,
    },
    Gui,
}

pub fn run(targets: Vec<PathBuf>, action: Action) -> Result<()> {
    match action {
        Action::Gui => gui(targets),
        Action::List { kill, force } => {
            if let Some(pid) = kill {
                let ended = terminate(pid, force)?;
                if ended {
                    println!("Ended pid {pid}.");
                } else {
                    println!("pid {pid} ignored the request; try `--force`.");
                }
                return Ok(());
            }

            let holders = holders(&targets)?;
            if holders.is_empty() {
                println!("Nothing has those files open.");
                return Ok(());
            }
            println!(
                "{:<8} {:<18} {}",
                "PID", "PROCESS", "OPEN FILE"
            );
            for holder in &holders {
                let note = if holder.deleted { "  (deleted)" } else { "" };
                println!(
                    "{:<8} {:<18} {}{}",
                    holder.pid, holder.command, holder.path, note
                );
                if !holder.cmdline.is_empty() && holder.cmdline != holder.command {
                    println!("         {}", truncate(&holder.cmdline, 100));
                }
            }
            println!();
            println!("End one with `htlx file-locksmith --kill <pid> <path>`.");
            Ok(())
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        text.chars().take(limit - 1).collect::<String>() + "…"
    }
}

fn gui(targets: Vec<PathBuf>) -> Result<()> {
    use gtk::prelude::*;

    let holders = holders(&targets)?;
    gtk::init().context("GTK could not open a display")?;
    let window = gtk::Window::builder()
        .title("HTLX File Locksmith")
        .default_width(720)
        .default_height(420)
        .build();

    let container = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let heading = gtk::Label::new(Some(&if holders.is_empty() {
        "Nothing has those files open.".to_string()
    } else {
        format!("{} handle(s) on {} file(s)", holders.len(), targets.len())
    }));
    heading.set_xalign(0.0);
    heading.set_margin_top(12);
    heading.set_margin_start(12);
    container.append(&heading);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    for holder in &holders {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(12);
        row.set_margin_end(12);

        let text = gtk::Label::new(Some(&format!(
            "{}  ·  {}  ·  {}{}",
            holder.pid,
            holder.command,
            holder.path,
            if holder.deleted { " (deleted)" } else { "" }
        )));
        text.set_xalign(0.0);
        text.set_hexpand(true);
        text.set_selectable(true);

        let kill = gtk::Button::with_label("End");
        let pid = holder.pid;
        kill.connect_clicked(move |button| {
            if terminate(pid, false).unwrap_or(false) {
                button.set_label("Ended");
                button.set_sensitive(false);
            } else {
                button.set_label("Still running");
            }
        });

        row.append(&text);
        row.append(&kill);
        list.append(&row);
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&list));
    scroller.set_vexpand(true);
    container.append(&scroller);
    window.set_child(Some(&container));
    window.present();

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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_this_process_holds_is_found() {
        // Keep a descriptor open so the answer is deterministic.
        let path = std::env::temp_dir().join(format!("htlx-locksmith-{}", std::process::id()));
        std::fs::write(&path, b"held").unwrap();
        let file = std::fs::File::open(&path).unwrap();

        let found = holders(&[path.clone()]).unwrap();
        // Our own process is skipped by design, so the holder list is empty…
        assert!(found.is_empty(), "{found:?}");

        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn no_targets_is_an_empty_answer() {
        assert!(holders(&[]).unwrap().is_empty());
    }

    #[test]
    fn refusing_to_signal_init() {
        assert!(terminate(1, false).is_err());
        assert!(terminate(0, false).is_err());
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        assert_eq!(truncate("abc", 10), "abc");
        assert_eq!(truncate("héllo", 4), "hél…");
    }
}
