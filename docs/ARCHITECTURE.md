# HTLX architecture

Three processes, one configuration file, one socket.

```
                    ~/.config/htlx/config.toml
                              │
        ┌─────────────────────┼──────────────────────┐
        │                     │                      │
  htlx-settings          htlxd (daemon)           htlx (CLI + overlays)
  GTK4 dashboard         holds live state         one shot per invocation
        │                     │                      │
        └───── unix socket ───┘        Hyprland IPC sockets ──┐
                (JSON lines)                                  │
                                                    .socket.sock / .socket2.sock
```

## Why three processes

A settings window, a long-running service, and a command that a keybinding runs
have genuinely different lifetimes. Collapsing them would mean either a daemon
that also draws windows (and therefore cannot be restarted while a window is
open) or a GUI whose helpers die whenever it closes.

* **`htlxd`** owns what a one-shot process cannot: the set of pinned windows that
  must be re-raised, the logind inhibitor that must outlive the command that
  started it, the event stream subscription, and the optional input watchers.
* **`htlx`** is the front door. Every utility is a subcommand, so a keybinding is
  always `htlx <utility>`. Overlays are built in this process, never in the
  daemon: a Wayland surface belongs to the process that created it, and the
  daemon must not be blocked by an open window.
* **`htlx-settings`** writes the same `config.toml` the CLI reads. There is no
  second source of truth, and no Apply button: a change is written, the daemon is
  told to reload, and the keybind fragment is regenerated.

## Configuration

TOML, one table per module, unknown keys preserved:

```toml
[general]
theme = "auto"
overlay_opacity = 0.92
notify = true

[modules.always-on-top]
enabled = true
shortcut = "SUPER, T"

[modules.always-on-top.options]
raise_interval_ms = 250
```

`Config::load` never fails. A file that does not parse yields defaults **without
rewriting the file**, so a typo cannot delete a user's settings. `ensure_defaults`
adds modules introduced by a newer version and leaves everything else alone.

## The socket protocol

`$XDG_RUNTIME_DIR/htlx/daemon.sock`, mode 0600, one JSON object per line:

```json
{"id":1,"cmd":"awake.on","args":{"mode":"timed","minutes":30}}
{"id":1,"ok":true,"data":{"message":"awake for 30 minutes"}}
```

Failures carry `ok: false` and an `error` string that the CLI prints verbatim. A
missing daemon is not an error condition for most commands: `htlx always-on-top`
falls back to a direct Hyprland call and says so when the result will not
survive the next focus change.

Commands: `ping`, `status`, `reload`, `shutdown`, `module.set`, `module.shortcut`,
`aot.toggle|on|off|list`, `awake.on|off|toggle|status`, `mouse.highlighter`.

## Hyprland integration

### Sockets

`.socket.sock` takes a command and returns a reply; `.socket2.sock` streams
`event>>data` lines. Both live under `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/`,
with `/tmp/hypr/...` as a fallback for older sessions. `HTLX_HYPR_SOCKET`
overrides the location for tests.

### Keybinds

HTLX never grabs a key. `htlx binds install` first picks the configuration
language: Lua when `~/.config/hypr/hyprland.lua` exists (Hyprland 0.55+,
Omarchy 4, which no longer read `.conf` files), hyprlang otherwise.

hyprlang:

1. renders `~/.config/hypr/htlx.conf` from the enabled modules and their
   shortcuts (`bind = SUPER SHIFT, T, exec, htlx always-on-top`);
2. appends `source = ~/.config/hypr/htlx.conf` to `hyprland.conf` **once**,
   after backing the file up;
3. runs `hyprctl reload`.

Lua:

1. reads the live binds (`hyprctl binds -j`) and leaves out any shortcut
   Hyprland already uses, unless `--force` (HTLX never `hl.unbind`s a default);
2. renders `~/.config/hypr/htlx.lua` with
   `hl.bind("SUPER + SHIFT + T", hl.dsp.exec_cmd("htlx always-on-top"), { description = "htlx: always-on-top" })`;
3. appends a `-- >>> htlx >>>` … `-- <<< htlx <<<` block to the end of
   `hyprland.lua` **once** (`require("hypr.htlx")` on Omarchy's module layout,
   a `dofile` otherwise), after backing it up to `hyprland.lua.htlx-backup`;
4. runs `hyprctl reload` and reports `hyprctl configerrors`.

A shortcut is `MODS, KEY` with modifiers from Hyprland's own vocabulary
(`SUPER`, `SHIFT`, `CTRL`, `ALT`, `MOD2`…). Key names are normalised to xkb
keysyms: `SPACE` → `space`, `SLASH` → `slash`, `F1` stays `F1`, `t` → `T`.
`htlx binds check` validates every shortcut and compares the resulting
modmask/key pair against `hyprctl binds -j`, so a collision with an existing
binding is reported rather than silently shadowed.

### Always on top

Hyprland has no keep-above flag. The mapping is:

1. `setfloating` if the window is tiled,
2. `pin` (which also shows it on every workspace),
3. `alterzorder top` — and again every `raise_interval_ms`, because Hyprland
   re-stacks on focus changes.

The daemon owns the address set; `closewindow` events remove entries that no
longer exist. The CLI's direct path does steps 1–3 once and says plainly that the
result will not survive a focus change.

### FancyZones

Layouts are integer cell grids (`columns-2`, `grid-3x2`, `priority-left`, …), so
zone geometry is exact and testable. Applying a zone floats the window and uses
`movewindowpixel exact` / `resizewindowpixel exact` with an `address:` selector.
`next`/`prev` find the current zone by the window's centre and step through the
list. There is deliberately no drag-to-snap: detecting a compositor drag from
outside the compositor needs pointer confinement that Wayland does not expose,
and a poll-based approximation fights the user's own window placement.

## Overlays

Every picker is the same construction:

* a fullscreen `gtk::Window` on the focused monitor,
* a `gtk::Picture` showing a frozen `grim` capture,
* a `gtk::DrawingArea` painting a **scene**: a list of rectangles, lines, text
  and arrows described as data.

Modules mutate the scene and ask for a redraw; they never touch cairo. That is
why `Scene` is unit-testable and why adding a picker does not add a dependency.

The magnifier in the colour picker is a grid of solid squares painted from the
capture, and the ruler's edge snapping compares luminance gradients along the
axis — both need no image blitting and no cairo surface API.

Escape always cancels. Every overlay closes its window and drains the main
context before returning, so the next module's window is not fighting the last
one for the foreground.

## Input, without bindings crates

`htlx-input` talks to `/dev/input/event*` and `/dev/uinput` through three
`libc::ioctl` calls and a `#[repr(C)]` mirror of `struct input_event`. The kernel
ABI is frozen; wrapper crates are not. The unsafe code is confined to that crate,
and its tests assert the ioctl request values (`EVIOCGRAB == 0x40044590`,
`UI_DEV_SETUP == 0x405c5503`) so an ABI mistake fails CI rather than a user's
session.

## Threads in the daemon

| Thread | Responsibility |
| --- | --- |
| main | accept and dispatch socket commands |
| `events_loop` | Hyprland event stream, reconnecting |
| `config_loop` | poll `config.toml` mtime, reload, regenerate keybinds |
| `aot::raise_loop` | re-raise pinned windows, drop closed ones |
| `awake::monitor_loop` | clear expired inhibitors, resume hypridle |
| `mouse_loop` | click highlighter, spawning one overlay per click |
| `accent_loop` | supervise the Quick Accent long-press listener |
| `signals_loop` | turn SIGTERM into an orderly shutdown |

Each loop checks the module's enabled flag every iteration rather than being
started and stopped, so toggling a module never races with thread creation.

## Failure behaviour

| Condition | Behaviour |
| --- | --- |
| No daemon | Direct implementation, or one line naming `systemctl --user start htlxd` |
| No Hyprland | Modules that need it return an error naming Hyprland; the rest work |
| Missing tool | Exit 69 with the package name, no partial overlay left behind |
| Broken config | Defaults for this run; the file is not touched |
| Stale socket | Removed before rebinding, only after a connection attempt fails |
| Daemon killed | The inhibitor child dies with it, so the machine can sleep again |
