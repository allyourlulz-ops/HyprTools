# HTLX utilities

Every utility, its options, and what it does differently from the Windows
original — because a faithful copy of PowerToys on Linux would be a copy of
things Linux does not have.

Maturity labels:

* **stable** — works on the happy path and degrades with a clear message; covered
  by tests for the parts that can be tested without a compositor.
* **beta** — works, with documented rough edges (a dependency you may not have, a
  case that needs a manual step).
* **experimental** — needs something unusual (a second machine, the `input`
  group, a reboot) and is not recommended as part of a daily loop yet.

---

## Always On Top — `htlx always-on-top [toggle|on|off|list]`

Pins the focused window above everything else.

Options: `raise_interval_ms` (default 250) — how often a pinned window is pushed
back on top.

**Difference from Windows:** there is no keep-above flag in Hyprland. A pinned
window is floated, pinned to every workspace, and re-raised on a timer because
Hyprland re-stacks on focus changes. Without the daemon this happens once, which
is useful but temporary; `htlx always-on-top list` says so rather than pretending.

## Awake — `htlx awake [on|off|toggle|status] [--mode M] [--minutes N] [--lid]`

Holds a logind inhibitor. Modes: `indefinite` (default), `timed --minutes N`,
`lid` (also ignores the lid switch).

Options: `default_mode`, `default_minutes`, `pause_hypridle` (default true),
`schedules` — time-of-day windows kept awake automatically.

### Schedules

A `schedules` list keeps the machine awake during fixed times of day:

```toml
[[modules.awake.options.schedules]]
name = "Work"
days = ["mon", "tue", "wed", "thu", "fri"]
start = "09:00"
end = "17:00"
```

Days are weekday names or three-letter abbreviations; times are 24-hour `HH:MM`.
A schedule is active from `start` up to (not including) `end`; when `end` is
earlier than `start` it runs past midnight into the next day. While any schedule
is active the daemon holds the same idle and sleep inhibitor Awake uses and
releases it when the last one ends; `htlx awake status` names the schedule in
effect. A schedule without a name, valid days or distinct valid times is skipped
with a note rather than breaking the rest.

**How:** `systemd-inhibit --what=idle:sleep[:handle-lid-switch] ... sleep <duration>`.
The inhibitor lives exactly as long as that child, so a crashed daemon cannot
leave the machine unable to sleep. `pause_hypridle` sends hypridle SIGUSR1 while
awake and SIGUSR2 on release (best effort: hypridle has no query for its pause
state).

## Color Picker — `htlx color-picker [--format hex|rgb|hsl|hsv|cmyk] [--point X,Y] [--copy|--no-copy]`

Freezes the focused monitor, magnifies the pixels under the pointer, and shows
HEX, RGB, HSL, HSV and CMYK at once. Click or Enter copies the selected notation.
`--point X,Y` samples a single pixel for scripts (add `--copy` to also copy).

Options: `magnifier` (default true), `magnifier_zoom` (default 12).

Picked colours are appended to `$XDG_CACHE_HOME/htlx/color-history.txt`.

**Difference from Windows:** the magnifier is drawn from a frozen capture, so it
is exact at any zoom; PowerToys magnifies a live screen.

## FancyZones — `htlx fancy-zones [pick|send N|next|prev|list|use ID|edit|capture|drag-snap --address A]`

Per-monitor window layouts, with a visual editor for your own.

Options: `layout` (default `columns-2`), `gap` (default 8 px), `layouts` — a table
of per-monitor overrides, and `custom` — the layouts the editor saved.

Built-in layouts: `columns-2`, `columns-3`, `rows-2`, `rows-3`, `grid-2x2`,
`grid-3x2`, `priority-left`, `focus-centre`.

### The layout editor

`htlx fancy-zones edit` opens a fullscreen editor over the focused monitor's
current layout, on a frozen screenshot:

| Action | Result |
| --- | --- |
| drag an edge or corner | resize that zone; the opposite side stays put |
| drag inside a zone | move it |
| drag from empty space | draw a new zone |
| `tab` | select the next zone |
| `d` / `Delete` | delete the selected zone |
| `g` | show or hide the grid |
| `r` | reset to the layout you started from |
| `s` / `Enter` | save (asks for a name unless `--name` was given) |
| `Esc` | cancel, nothing is written |

Dragged edges snap to the grid and to the edges of neighbouring zones, so a
tiling layout is easy to hit exactly. The editor refuses to save a layout with
overlapping zones, zones outside the work area, or zones smaller than 4 % of the
area — a bar at the bottom names the problem while you drag.

`--from <layout>` starts from another layout; `--name <name>` skips the dialog:

```sh
htlx fancy-zones edit --from grid-3x2 --name "Coding"
```

### Capturing the current layout

`htlx fancy-zones capture` turns the tiled windows on the focused monitor into a
custom layout: each window's geometry becomes a zone in fractions of the monitor's
work area. Floating windows and windows that overlap one already taken are
skipped with a note. The result is validated like an edited layout (zones must
stay inside the work area, be at least 4 % of it and not overlap), then asks for
a name and saves it as a custom layout assigned to that monitor. With no tiled
window to capture it says so and changes nothing.

### How custom layouts are stored

Zones are **fractions of the work area**, not pixels, so one layout fits every
monitor it is assigned to:

```toml
[modules.fancy-zones.options]
layout = "columns-2"

[modules.fancy-zones.options.layouts]
eDP-1 = "coding"          # per-monitor choice wins over `layout`

[modules.fancy-zones.options.custom.coding]
name = "Coding"

[[modules.fancy-zones.options.custom.coding.zones]]
x = 0.0
y = 0.0
w = 0.6
h = 1.0
# … one table per zone
```

`pick`, `send N`, `next`/`prev` and the shortcuts all read the layout for the
monitor they act on, so a saved layout is live as soon as it is saved. A custom
layout that no longer validates — hand-edited into overlapping zones, say — is
ignored with a note rather than handing Hyprland windows stacked on each other.

Because the geometry is fractional, one layout is reused on every monitor it is
assigned to, whatever their resolution. Editing on a second monitor and saving
under another name is the way to keep a different geometry for it; the editor
assigns only the monitor it was opened on.

### Snap on drag

Off by default. Turn it on with `snap_on_drag = true` (the dashboard's "Snap on
drag" switch) and pick the modifier with `snap_modifier` (`SUPER` by default):

```toml
[modules.fancy-zones.options]
snap_on_drag = true
snap_modifier = "SUPER"
```

Then hold the modifier, drag a window, and let go with the pointer inside a zone:
the zone lights up while you drag and the window drops into it. Dropping outside
every zone leaves the window where it is.

How it works, because the mechanism decides the feel:

* The daemon watches Hyprland's `movewindow` events. Three moves for the same
  window within half a second is a drag; a layout reflow or a `htlx fancy-zones
  send` produces one or two, so neither is mistaken for one.
* The modifier is checked by reading the keyboards, since Hyprland does not
  report modifier state. That needs the `input` group, like Mouse Utilities; the
  dashboard reports when it is missing and the feature stays inert.
* It then starts `htlx fancy-zones drag-snap --address …` for that one drag. That
  process follows the same window's move events, reads the cursor position when
  one arrives, and paints the target zone in a transparent fullscreen overlay —
  the desktop and the dragged window stay visible, only the zone lights up.
* Hyprland reports no mouse-button release to clients, so the **drop is the
  moment the window stops moving** (300 ms of quiet). Releasing and holding still
  are therefore the same thing; if you pause mid-drag over a zone, the window
  snaps there and keeps following the pointer if you carry on.

Focus is handed back to the window after the overlay closes.

**Difference from Windows:** the snap lands when the pointer comes to rest rather
than on button-up, because the compositor does not tell clients when a button is
released. Everything else is the Windows behaviour: hold the modifier, drop on a
zone. The explicit `pick`, `send N` and `next`/`prev` actions remain for when you
would rather not drag.

### Window rules

A `rules` list sends a window into a zone as it opens, without touching it:

```toml
[[modules.fancy-zones.options.rules]]
class = "firefox"           # or `title`: a plain substring of the window
zone = 2                    # 1-based, as `send 2` counts
layout = "coding"           # optional: the monitor's own layout otherwise
```

The daemon watches Hyprland's `openwindow` events, takes the first rule (in the
order they are written) whose class or title contains the rule's text, and once
the window is mapped places it with the same geometry `send` uses — on the
monitor the window opened on, or in the layout the rule names.

A window that matches no rule is left where Hyprland put it. A rule that names a
zone the layout does not have, or a layout that does not exist, is skipped with
a note (in the daemon's output) rather than moving the window somewhere else.
A rule missing its zone or naming neither a class nor a title is skipped the same
way. Rules only run while FancyZones is enabled.

## Preview Pane — `htlx preview <file> [--json] [--dpi N]`

Previews images, SVG, Markdown, PDF and text without opening an editor.

Options: `dpi` (default 110) — PDF rasterisation resolution.

`--json` prints `{path, kind, bytes, handled}` so a file manager can decide
whether to hand a file over. Integration scripts ship in
`data/integrations/` (Nautilus/Nemo/Caja, Thunar, yazi).

**Difference from Windows:** there is no single Explorer to extend, so HTLX
provides the previewer plus scripts for the file managers people actually use.

## File Locksmith — `htlx file-locksmith <path…> [--kill PID] [--force] [--gui]`

Lists the processes holding a path open, reading `/proc/<pid>/fd` directly. Also
reports files that were deleted while still open.

**Difference from Windows:** none needed — `/proc` gives the same answer `lsof`
does, and this needs no root.

## Host File Editor — `htlx hosts-editor [show|validate|add IP NAME…|remove NAME|gui]`

Parses `/etc/hosts` into entries, validates addresses and hostnames, detects
duplicates, and writes through `pkexec` after taking a timestamped backup of the
original.

A file with problems is refused **before** a password prompt appears.

## Image Resizer — `htlx image-resizer -w SIZE [-h N] [-p PERCENT] [-f FORMAT] [-q N] [--out DIR] [--replace] <files…>`

Sizes: `1200`, `1200x800`, `x800`, `50%`. Aspect ratio is preserved when only one
dimension is given. Without `--replace` the result is written beside the original
with a suffix (`_resized`).

Options: `suffix`, `quality` (JPEG, default 90).

## Keyboard Manager — `htlx keyboard-manager [list|apply|listen]`

One table of `from → to` remaps, two backends.

Options: `backend` (`keyd` or `hyprland`), `remap`, a list of tables:
`remap = [{ from = "capslock", to = "esc" }]`, and the shortcut profiles
`profiles` and `active_profile` below.

* `keyd` — writes `/etc/keyd/htlx.conf` and reloads keyd. True remapping, every
  application, including the TTY. Needs root once.
* `hyprland` — binds each `from` key (and `SHIFT` + it) to `wtype`, which
  types the target key. No root, compositor-only. Key names are keyd's
  (`capslock`, `esc`, `rightalt`) and are translated to the xkb keysyms
  Hyprland and `wtype` read (`Caps_Lock`, `Escape`, `Alt_R`).
  * **Lua config (Hyprland 0.55+, Omarchy 4)** — when
    `~/.config/hypr/hyprland.lua` exists, `apply` writes
    `~/.config/hypr/htlx-remaps.lua` with plain calls such as
    `hl.bind("Caps_Lock", hl.dsp.exec_cmd("wtype -k Escape"), { description = "remap: capslock -> esc" })`
    and appends its own block to the end of `hyprland.lua` once, next to the
    keybinds block from `htlx binds install`:

    ```lua
    -- >>> htlx-remaps >>>
    -- HyprToys keyboard remaps, managed by `htlx keyboard-manager apply`
    require("hypr.htlx-remaps")
    -- <<< htlx-remaps <<<
    ```

    (`dofile(...)` instead of `require` outside Omarchy's module layout; the
    first change keeps `hyprland.lua.htlx-backup`.) Applying again only
    rewrites `htlx-remaps.lua`. A leftover `htlx-remaps.conf`, which a Lua
    config never reads, is deleted. Then `hyprctl reload` runs and any
    `hyprctl configerrors` are printed.
  * **hyprlang (`hyprland.conf`, before 0.55)** — writes
    `~/.config/hypr/htlx-remaps.conf` (`bind = , Caps_Lock, exec, wtype -k Escape`);
    add `source = ~/.config/hypr/htlx-remaps.conf` to `hyprland.conf` once.

`listen` prints the key codes you press, to build a mapping without guessing.

### Shortcut profiles

A profile is a named set of shortcut overrides for other utilities, saved in the
module options:

```toml
[modules.keyboard-manager.options.profiles.work]
color-picker = "SUPER SHIFT, K"
awake = ""

[modules.keyboard-manager.options.profiles.present]
color-picker = "SUPER ALT, P"
```

Each key is a module id and each value is the shortcut that module uses while
the profile is active; an empty string unbinds that module. Modules the profile
does not name keep their configured shortcut.

`htlx keyboard profile work` makes `work` the active profile: it saves
`active_profile = "work"` in the module options, rewrites the Hyprland keybind
fragment with the overridden shortcuts and notifies the daemon.
`htlx keyboard profile --list` lists the saved profiles and marks the active
one. An unknown name fails with the profiles that do exist. With no
`active_profile` set, shortcuts behave as they do without profiles.

**Difference from Windows:** Linux has two genuinely different jobs here (kernel
level and compositor level) and one tool per job; HTLX gives one table and lets
you pick which job you mean.

## Mouse Utilities — `htlx mouse-utilities [find|highlight|crosshair|hide|status]`

* `find` — dims the screen and rings the pointer.
* `highlight` — toggles a click ripple on every mouse press (daemon, `input`
  group).
* `crosshair` — full-width crosshairs following the pointer until Escape.
* `hide` — sets Hyprland's `cursor:inactive_timeout` and `hide_on_key_press`.

Options: `spotlight_radius`, `hide_after_seconds`, `highlighter`.

**Known rough edge:** overlays are modal, so a click that lands within the ripple's
400 ms lifetime is consumed by the overlay rather than the application. This is
why the highlighter is off by default.

## Mouse Without Borders — `htlx mouse-without-borders [host|join ADDRESS|status]`

Streams this machine's keyboard and mouse to another HTLX instance over TCP.
Newline-delimited JSON; `{"t":"move","dx":1,"dy":-2}`.

Options: `port` (default 24800), `edge` (default `right`, or `left`, `top`,
`bottom`), `share_clipboard` (default true).

Requires the `input` group on the host (to read devices) and `/dev/uinput` on the
client (to replay them).

### Edge switching

When the pointer on the host reaches the configured `edge`, the host hands input
over: the client's pointer enters at its opposite edge at the same place along
it, and what the host reads is injected there. Reaching that edge on the client
hands input back, and the host's pointer returns to its own edge. The machine
that lets go shows a short overlay naming the machine that now has control.

Both ends need a virtual pointer (`/dev/uinput`) for this — the client to place
the pointer at the edge and to inject, the host to put its own pointer back on
return — and Hyprland for the pointer's position (`cursorpos`). An edge fires
only after the pointer has been clear of it, so arriving on an edge does not
bounce straight back.

Without either — no Hyprland, no virtual pointer on the host, or an `edge` that
is not one of the four — the link falls back to what it was before: the host
streams everything from the start as soon as the client connects, and control
returns only when the host is stopped.

### Clipboard sharing

While the link is up, text copied on either machine is put on the other's
clipboard, through the same link and the same `wl-paste`/`wl-copy` clipboard
access the clipboard history uses. Text that came from the peer is remembered so
the watcher does not send it straight back; images are not shared, and an empty
clipboard is ignored. `share_clipboard = false` turns sharing off. Both ends
need `wl-clipboard`.

**Difference from Windows:** the pointer is not confined while the client has
it. Wayland exposes no pointer confinement to a client, so the host's pointer
parks against its edge while the client's moves arrive as injected relative
motion, and the host's pointer is warped back to the edge when input returns.
Run both ends under `tmux` or a systemd user unit.

## Paste as Plain Text — `htlx paste-plain-text [--no-keystroke]`

Replaces the clipboard with its own plain-text flavour, then sends Ctrl+V. The
clipboard really holds plain text afterwards — HTLX does not restore the rich
version, because the user asked for the plain one.

`--no-keystroke` only rewrites the clipboard, which is what you want when the
target application has its own paste binding.

## HyprRename — `htlx hypr-rename <paths…> -s SEARCH [-r REPLACE] [--regex] [--ignore-case] [--recursive] [--apply] [--number-from N]` / `--preset NAME` / `--undo`

Previews every rename before touching anything, refuses collisions, and writes a
reverse mapping so `--undo` can put names back.

Without `--regex` the search text is literal, so a `.` in a filename is a dot.

### Presets

Save named rules in the module options and run one by name:

```toml
[[modules.hypr-rename.options.presets]]
name = "screenshots"
search = "Screenshot"
replace = "shot"
regex = false
ignore_case = true
```

`htlx hypr-rename --preset screenshots <files…>` runs the preset's `search`,
`replace`, `regex` and `ignore_case`, with the same preview, collision check,
`--apply` and `--undo` as `-s`. `replace` defaults to empty; `regex` and
`ignore_case` default to false. `--recursive`, `--apply` and `--number-from`
still come from the command line.

A preset needs a `name` and a non-empty `search`; one without is skipped with a
note so a typo does not hide the rest. The dashboard lists the saved presets by
name. An unknown `--preset` lists the ones that are saved.

## HTLX Run — `htlx run [--query Q] [--stdout]`

Launcher over applications, open windows, files, a calculator and shell commands.
Prefixes: `=` for arithmetic, `>` for a shell command, `:` for a Hyprland
dispatcher. `--stdout` prints ranked results instead of opening the window, which
is also how the ranking is tested.

## Quick Accent — `htlx quick-accent [--base C] [--out PATH] [--listen]`

Picks accented characters from a grid. `--listen` watches keyboards for a long
press (320 ms) and opens the picker for the letter released, then replaces the
typed letter with the chosen accent.

Requires the `input` group and `wtype`.

**Difference from Windows:** the PowerToys mechanism (hold a letter, choose) needs
a key grab. HTLX offers the picker unconditionally and the long-press behaviour
only where it can do it without stealing your keyboard.

**Known rough edge:** with key repeat enabled, more than one character may have
reached the application before the accent is inserted; only one is removed.

## Registry Preview — `htlx registry-preview [show|preview FILE|apply FILE] [--path P]`

The Linux equivalent of the registry is dconf, so this previews, diffs and applies
dconf dumps. `apply` writes the current values to a backup file in the cache
before loading.

`preview` prints `+ added`, `- removed` and `~ changed` lines and changes nothing.

## Screen Ruler — `htlx screen-ruler [--copy] [--radius N] [--threshold N]`

Drag to measure. Both ends snap to the strongest luminance edge within the radius,
so measuring a gap or a border lands on the real pixel boundary. `c` copies the
size.

Options: `snap_radius` (default 8), `snap_threshold` (default 24).

## Shortcut Guide — `htlx shortcut-guide`

Fullscreen overlay of the shortcuts Hyprland currently has bound, grouped by
whether they apply to the focused application, the globals, and any submaps. The
list comes from `hyprctl binds -j`, so it cannot go stale. Any key dismisses.

## Text Extractor — `htlx text-extractor [-l LANG] [--no-copy] [--no-stdout]`

Select a region, OCR it with tesseract, copy the text. The crop comes from the
frozen overlay capture, so the result matches exactly what was framed.

Options: `language` (default `eng`).

## Video Conference Mute — `htlx video-conference-mute [toggle|mic|camera|mute|unmute|status]`

Microphone: exact, through `wpctl set-mute @DEFAULT_AUDIO_SOURCE@`.
Camera: Linux has no supported per-application camera switch, so this runs a
command you configure — by default unloading `uvcvideo` through pkexec.

Options: `camera_block_command`, `camera_unblock_command`.

A failing camera command prints its error and does not undo the microphone change.

## ZoomIt — `htlx zoomit [zoom|draw|record|stop|status]`

* `zoom` — frozen screen at 2×; scroll or `+`/`-` to change, pointer steers.
* `draw` — annotate the frozen screen. Tools: `p` pen, `r` rectangle, `a` arrow;
  drag to draw the shape from the press point. Colours `1`–`4`, width `[`/`]`,
  `u` undo (the last shape, whatever its kind), `e` erase, `s` save, `c` save
  and copy. Rectangle and arrow are rasterised into the saved PNG with the same
  brush the pen uses.
* `record` — record through `wf-recorder`; `stop` finishes the file.

Options: `zoom_start`, `zoom_step`.

Annotations are rasterised into the PNG with a Bresenham brush, so saving needs
nothing but the `image` crate.

## Clipboard History — `htlx clipboard-history [pick|watch|capture]`

Keeps what was copied. `watch` runs `wl-paste --watch`, which starts `capture`
each time a new selection appears; each capture reads the clipboard's type and
stores its contents on disk. `pick` opens a launcher-style overlay over the
stored entries: type to search, `↑`/`↓` to move, `Enter` to paste, `Ctrl+P` to
pin. The search is the launcher's fuzzy matcher over each entry's one-line
preview.

Pasting rewrites the clipboard with the entry, using the MIME type it was stored
with, and then sends Ctrl+V through `wtype`; without `wtype` the entry is left
on the clipboard to paste by hand. The data is read with `wl-paste --type`, so
the text comes without the newline wl-paste adds to terminals.

Options: `limit` (default 50) — how many unpinned entries the history keeps.
Pinned entries stay beyond the cap, and unpinning an entry puts it back in the
rotation, where it may be the oldest and go straight away. Copying the same
bytes again moves the entry back to the front rather than adding a second copy.

The history lives in `$XDG_DATA_HOME/htlx/clipboard-history` (usually
`~/.local/share/htlx/clipboard-history`), readable only by your user; the index
is written beside it and renamed into place.

**Difference from Windows:** Win+V is built into the shell; HTLX's picker is its
own window, and the history only fills while `htlx clipboard-history watch` is
running.

---

## Options reference

| Module | Options |
| --- | --- |
| always-on-top | `raise_interval_ms` |
| awake | `default_mode`, `default_minutes`, `pause_hypridle`, `schedules` |
| color-picker | `magnifier`, `magnifier_zoom` |
| fancy-zones | `layout`, `gap`, `layouts` (per monitor), `custom` (saved layouts), `snap_on_drag`, `snap_modifier`, `rules` |
| preview-pane | `dpi` |
| image-resizer | `suffix`, `quality` |
| keyboard-manager | `backend`, `remap`, `active_profile`, `profiles` |
| mouse-utilities | `spotlight_radius`, `hide_after_seconds`, `highlighter` |
| mouse-without-borders | `port`, `edge`, `share_clipboard` |
| hypr-rename | `presets` |
| run | `max_results` |
| screen-ruler | `snap_radius`, `snap_threshold` |
| text-extractor | `language` |
| video-conference-mute | `camera_block_command`, `camera_unblock_command` |
| zoomit | `zoom_start`, `zoom_step` |
| clipboard-history | `limit` |

Everything else is configured by enabling it and giving it a shortcut:

```toml
[modules.screen-ruler]
enabled = true
shortcut = "SUPER SHIFT, R"

[modules.screen-ruler.options]
snap_radius = 12
```
