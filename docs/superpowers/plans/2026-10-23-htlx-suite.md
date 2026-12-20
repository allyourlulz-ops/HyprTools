# HTLX — HyprToys for Linux Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One installable suite — a settings dashboard, a background daemon and 21 individually enabled utilities — that reproduces the PowerToys feature set on Linux with first-class Hyprland integration.

**Architecture:** Three processes. `htlxd` is a per-session daemon that owns the state no single-shot process can hold (always-on-top pins, awake inhibitors, Hyprland event stream, mouse/click listeners, cross-device link). `htlx` is the single front door: a CLI plus the GUI utilities (overlays and windows) that a keybinding or a file-manager script invokes. `htlx-settings` is the GTK4/libadwaita dashboard. All three share `HTLX` config at `$XDG_CONFIG_HOME/htlx/config.toml` and talk over a JSON-lines unix socket in `$XDG_RUNTIME_DIR/htlx/`. Global shortcuts are *not* grabbed: they are compiled into a Hyprland keybind fragment that Hyprland sources, which is the only mechanism that survives Wayland's no-global-hooks rule.

**Tech Stack:** Rust 2021 (workspace, 7 crates), GTK4 + libadwaita for UI, `serde`/`toml` for config, `image` for raster ops, raw `libc` for evdev/uinput, systemd-logind for inhibitors, `grim`/`slurp`/`tesseract`/`wl-clipboard`/`wtype`/`wpctl` as external tools where Linux already has them.

**Spec:** the user's feature list in this conversation (21 utilities), transcribed into `docs/MODULES.md` as the normative per-module contract.

## Global Constraints

- Rust 1.79+, edition 2021, no `unsafe` outside `htlx-input` (evdev/uinput ioctls) and `htlx-hypr` (nothing).
- Hyprland `>= 0.40` is the supported compositor; every Hyprland-only path must degrade to a clear message, never a panic, on another compositor.
- No background process may be required for a one-shot utility to work: every keybinding target must also work by hand from a terminal.
- Never write outside `$XDG_CONFIG_HOME/htlx`, `$XDG_RUNTIME_DIR/htlx`, `$XDG_CACHE_HOME/htlx`, and the explicit destinations a user picks (image output dir, renamed files, `/etc/hosts` through `pkexec` with a backup).
- All user-facing strings are English, sentence case, no exclamation marks.
- Modules ship a maturity label: `stable`, `beta`, `experimental`. `experimental` modules must say in the UI what is missing.

## Review Focus

- **No compositor:** `htlx aot toggle` under GNOME/Wayland must print one actionable line, not hang on a missing socket.
- **Daemon absent:** every `htlx` subcommand that would talk to the daemon must fall back to a direct implementation or say "daemon not running; start it with `systemctl --user start htlxd`".
- **Missing external tool:** color picker without `grim`, OCR without `tesseract`, mic mute without `wpctl` — each names the package, exit code 69, no partial overlay left on screen.
- **Overlay leak:** Escape, click-outside, monitor hotplug and daemon stop must all destroy overlay windows; a stuck fullscreen input-grabbing window on a Wayland session is unrecoverable by the user.
- **Config corruption:** a hand-edited `config.toml` with unknown keys or a bad shortcut must be preserved on load (unknown keys kept, bad shortcut reported by `htlx binds check`), never silently rewritten to defaults.

---

### Task 1: Workspace and core model

**Files:** Create `Cargo.toml`, `crates/htlx-core/src/{lib,paths,module,config,protocol,ipc,util}.rs`, `.gitignore`

**Interfaces:**
- Produces: `htlx_core::paths::{config_file, runtime_dir, socket_path, hypr_dir, cache_dir}`, `htlx_core::module::{MODULES, ModuleInfo, find, Maturity}` with `ModuleInfo { id, title, summary, icon, default_shortcut, action, maturity, needs }`, `htlx_core::config::{Config, ModuleConfig, General}` where `Config::load()`, `.save()`, `.module(id)`, `.enabled(id)`, `.set_enabled(id, bool)`, `.set_shortcut(id, &str)`, `.ensure_defaults()`; `ModuleConfig { enabled, shortcut, options: toml::Table }` with `str_or/i64_or/bool_or/f64_or`; `htlx_core::protocol::{Request, Response}`; `htlx_core::ipc::{call, is_running, Client}`; `htlx_core::util::{which, run, run_output, timestamp, expand}`.

- [ ] **Step 1:** `Config::load` on a missing file returns defaults with all 21 modules present; on a syntactically invalid file it returns defaults and keeps the broken file untouched.
- [ ] **Step 2:** Round-trip test: `Config::default().to_toml()` parsed back equals the original module set and shortcuts.
- [ ] **Step 3:** `MODULES` is asserted to have 21 entries with unique ids in the spec's order (`cargo test -p htlx-core`).
- [ ] **Step 4:** `cargo build -p htlx-core` passes.

### Task 2: Hyprland client

**Files:** Create `crates/htlx-hypr/src/{lib,client,events,binds,windows}.rs`

**Interfaces:**
- Produces: `Hypr::connect()`, `.cmd(&str) -> Result<String>`, `.json(&str) -> Result<Value>`, `.dispatch(&str)`, `.keyword(&str,&str)`, `.active_window() -> Result<Option<Window>>`, `.clients()`, `.monitors()`, `.cursor_pos()`, `.binds()`, `.notify(i32,i32,&str,&str)`; `EventStream::connect()`, `.next_event() -> Option<Event>` with `Event { name, data }`; `windows::{Window, Monitor}` with `Window::rect()`; `binds::{Binding, parse_shortcut, format_shortcut, generate_conf, install, remove, conflicts}`.
- Consumes: `htlx_core::config::Config`.

- [ ] **Step 1:** `parse_shortcut("SUPER SHIFT, T")` yields mods `["SUPER","SHIFT"]`, key `"T"`; `parse_shortcut("nonsense")` yields `None`; `format_shortcut` round-trips.
- [ ] **Step 2:** `generate_conf` emits one `bind = ... exec, htlx <action>` line per enabled module with a non-empty shortcut, and no line for a disabled module.
- [ ] **Step 3:** Key normalisation covers `SPACE`→`space`, `SLASH`→`slash`, `F1`→`F1`, `t`→`T` (test per case).
- [ ] **Step 4:** `install` writes the fragment, then appends `source = ...` to `hyprland.conf` at most once (idempotent test against a temp dir via `HTLX_HYPR_DIR` override).
- [ ] **Step 5:** `cargo test -p htlx-hypr` passes; `Hypr::connect()` without `HYPRLAND_INSTANCE_SIGNATURE` returns an error containing "Hyprland".

### Task 3: Input layer (evdev/uinput)

**Files:** Create `crates/htlx-input/src/{lib,evdev,uinput,keys}.rs`

**Interfaces:**
- Produces: `evdev::{devices, Reader, is_keyboard, Event}` where `Reader::open(Path)`, `.grab(bool)`, `.read(&mut Vec<Event>)`, `.name()`; `uinput::{Injector, InjectorKind}` where `Injector::new(InjectorKind::Keyboard|Pointer)`, `.key(code, down)`, `.rel(code, v)`, `.button(code, down)`, `.sync()`; `keys::{code_name, KEY_A, KEY_ENTER, KEY_LEFTCTRL, is_modifier}`.
- Consumes: nothing but `libc`.

- [ ] **Step 1:** `keys::code_name(30) == "KEY_A"`, `keys::is_modifier(KEY_LEFTMETA)`, `keys::name_to_code("KEY_SPACE") == Some(57)`.
- [ ] **Step 2:** `devices()` returns only existing paths; `Reader::open` on a missing path is an `io::Error` with kind `NotFound`, never a panic.
- [ ] **Step 3:** `Injector::new` on a machine without `/dev/uinput` returns `ErrorKind::PermissionDenied` and the message names the `input` group.
- [ ] **Step 4:** `cargo test -p htlx-input` passes (no device needed for the pure tests).

### Task 4: Daemon

**Files:** Create `crates/htlxd/src/{main,state,server,aot,awake,mouse,accent,snap,mwb,watch}.rs`

**Interfaces:**
- Consumes: all of Tasks 1–3.
- Produces: socket commands `ping`, `status`, `reload`, `shutdown`, `module.set{id,enabled}`, `module.shortcut{id,shortcut}`, `aot.{toggle,on,off,list}`, `awake.{on,off,toggle,status}`, `zones.snap{on}`.

- [ ] **Step 1:** `htlxd` starts, creates the socket with mode 0600, answers `ping`, and exits cleanly on `shutdown` (socket removed).
- [ ] **Step 2:** `aot.on` on a Hyprland session with a focused window floats it, pins it and records its address; `aot.off` drops it; `status` reports both.
- [ ] **Step 3:** the re-raise loop re-issues `alterzorder top` for pinned addresses at `raise_interval_ms` and drops addresses reported closed by the event stream.
- [ ] **Step 4:** `awake.on` blocks idle+sleep through `systemd-inhibit`, pauses `hypridle` when configured, and `awake.off` kills the inhibitor child and resumes `hypridle`.
- [ ] **Step 5:** `cargo build -p htlxd` passes.

### Task 5: Overlay layer and capture

**Files:** Create `crates/htlx-utils/src/{overlay,capture,clipboard}.rs`

**Interfaces:**
- Produces: `capture::{focused_monitor, capture, Region, load}`, `overlay::{run, Overlay, Event}` where `Overlay::new(region)`, `.draw(fn)`, `.on_key(fn)`, `.on_click(fn)`, `.on_move(fn)`, `.on_scroll(fn)`, `.show()`; `clipboard::{copy, paste, paste_plain}`.

- [ ] **Step 1:** `Region::contains`, `Region::to_local` and `Region::crop` are unit-tested (pure geometry, no GTK).
- [ ] **Step 2:** `capture::focused_monitor` returns the focused monitor from `hyprctl monitors -j` and an error naming `grim` when capture fails.
- [ ] **Step 3:** `clipboard::copy` uses `wl-copy` when present and never blocks longer than 2 s.

### Task 6: The 21 utilities

**Files:** Create `crates/htlx-utils/src/{aot,awake,colorpicker,fancyzones,preview,locksmith,hosts,resizer,keyboard,mouse,mwb,paste,renamer,run,accent,registry,ruler,guide,ocr,vc_mute,zoomit}.rs` (one per module) plus `lib.rs` re-exports.

**Interfaces:** each module exposes `pub fn run(opts) -> anyhow::Result<()>` where `opts` is a per-module struct built by the CLI; `fancyzones` additionally exposes `layouts()`, `zones_for(monitor, layout)`, `snap_target(region, point)`, `apply(window, zone)`.

- [ ] **Step 1:** Pure logic gets tests: `fancyzones::zones_for` grid math, `run::fuzzy_score`, `run::eval_expr`, `renamer::apply_pattern`, `hosts::parse`, `registry::diff`, `ruler::snap_edge` on a synthetic gradient.
- [ ] **Step 2:** Each module prints a single actionable line and exits 69 when its external tool is missing.
- [ ] **Step 3:** `cargo test -p htlx-utils` passes.
- [ ] **Step 4:** `cargo build -p htlx-utils` passes.

### Task 7: CLI front door

**Files:** Create `crates/htlx/src/{main,cli}.rs`

**Interfaces:** `htlx <module> [args]`, `htlx status`, `htlx enable|disable <id>`, `htlx shortcuts`, `htlx binds install|check|conflicts|remove`, `htlx daemon start|stop|status`, plus one subcommand per module named after its id.

- [ ] **Step 1:** `htlx --help` lists all 21 modules with their maturity.
- [ ] **Step 2:** `htlx status` works with and without the daemon running.
- [ ] **Step 3:** Unknown module id exits 2 with the id and the closest match.

### Task 8: Settings dashboard

**Files:** Create `crates/htlx-settings/src/{main,app,fields}.rs`

**Interfaces:** `app::run(args)`, `fields::for_module(id) -> Vec<Field>`, `Field { key, label, kind, default }`, `Kind::{Bool, Int, Float, Text, Choice(Vec<&str>)}`.

- [ ] **Step 1:** The dashboard lists all 21 modules with a working enable switch that persists to `config.toml` and pings `reload` when the daemon is up.
- [ ] **Step 2:** Every module with options in `docs/MODULES.md` has a field for each of them.
- [ ] **Step 3:** Shortcut editing validates through `parse_shortcut` and shows the conflict against existing Hyprland binds.
- [ ] **Step 4:** `cargo build -p htlx-settings` passes.

### Task 9: Packaging, integration scripts, docs

**Files:** Create `data/hypr/htlx.conf.in`, `data/systemd/htlxd.service`, `data/applications/*.desktop`, `data/integrations/{nautilus-htlx-resize,thunar-htlx-resize,yazi-htlx-preview}.{sh,toml}`, `PKGBUILD`, `install.sh`, `README.md`, `docs/MODULES.md`, `docs/ARCHITECTURE.md`, `.github/workflows/ci.yml`

- [ ] **Step 1:** `install.sh --prefix` installs binaries, desktop files, systemd unit and the Hyprland snippet, and is idempotent.
- [ ] **Step 2:** `PKGBUILD` builds with `cargo build --release --locked` and depends on the runtime tools each stable module needs.
- [ ] **Step 3:** CI builds and tests on Arch (container) and Ubuntu, and the run is green.

---

## As built: deviations from this plan

These are decisions the implementation had to make, recorded so the plan and the
code do not disagree.

| Planned | Built | Why |
| --- | --- | --- |
| `snap.rs` in the daemon (drag-to-snap) | Built as `htlxd/src/snap.rs` plus a per-drag helper (`htlx fancy-zones drag-snap`) | Building it needed two corrections to this plan: the drag is detected from a burst of `movewindow` events rather than by polling geometry, and zone maths stays in `htlx-utils` — the daemon has no GTK — so the helper owns the highlight and the drop while the daemon only checks the modifier and starts it. Hyprland reports no button release, so the drop is the moment movement stops. |
| `mwb.rs` in the daemon | `mwb.rs` as a foreground `host` / `join` mode | The link needs a supervised long-lived process on both ends and no shared state with the rest of the daemon. Running it under systemd or tmux is clearer than embedding it. |
| ZoomIt rectangle and arrow tools | Built alongside the pen: `r` and `a` pick them, dragging draws the shape, and both rasterise into the saved PNG with the same brush | The shapes were in the annotation enum from the start; finishing them needed the tool selection, the drag end-point and the rasterisation, which the roadmap picked up. |
| `cairo` used directly for painting | A retained-mode `Scene` of rectangles, lines, text and arrows, painted by one macro | Naming cairo's context type would add a direct `cairo` dependency that must stay version-locked to gtk4. The scene is also testable without a display. |
| `gtk4`/`libadwaita` as crate names | Renamed to `gtk` and `adw` in `[workspace.dependencies]` | That is the name the code and the gtk-rs documentation use; the rename makes the lib name irrelevant. |
| `--locked` everywhere, `--offline` in the PKGBUILD | Plain `cargo build` / `cargo test`; the PKGBUILD tries `--frozen` then falls back | There is no committed `Cargo.lock` in a fresh checkout, so those flags fail on the first run. |
| Four binaries: `htlx`, `htlxd`, `htlx-settings`, plus per-utility | Three binaries, with every utility a `htlx` subcommand | One keybinding target, one place to look up an action, no PATH of little symlinks. |

