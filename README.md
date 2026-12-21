# HTLX — HyprToys for Linux

A unified suite of 21 desktop utilities for Linux, with a settings dashboard, a
background daemon, and first-class Hyprland integration (it also works as plain
command-line tools on any Wayland session).

```
htlx-settings      the dashboard: every utility, one switch each
htlx               one command for every utility
htlxd              the daemon that holds pins, inhibitors and watchers
```

## Why the shape is what it is

Windows PowerToys relies on hooks that Linux does not have. Wayland forbids
global keyboard grabs and gives no process the right to see another's input. So
HTLX does not pretend otherwise:

* **Shortcuts are Hyprland's, not ours.** `htlx binds install` writes a
  keybind fragment that Hyprland loads (see [Keybinds](#keybinds)). Hyprland
  then owns the keybinding, which means shortcuts keep working when nothing else
  of HTLX is running — and never fight another tool for a grab.
* **Overlays are fullscreen toplevels, not layer-shell surfaces.** A fullscreen
  window needs no window rules in your configuration, so installing HTLX cannot
  break another tool's setup.
* **"Always on top" is float + pin + periodic re-raise.** Hyprland has no
  keep-above flag; re-issuing `alterzorder top` for pinned windows is the honest
  equivalent, and the daemon exists partly to do it.
* **Everything works without the daemon.** `htlx always-on-top`, `htlx awake`,
  `htlx color-picker` and friends all have a direct implementation. The daemon
  adds persistence, not capability.

## Install (Arch / Omarchy)

```sh
git clone https://github.com/htlx-linux/htlx
cd htlx
./install.sh                 # builds, installs, writes keybinds, enables the service
```

Or with the PKGBUILD: `makepkg -si`.

To build a portable AppImage instead:

```sh
sh ./packaging/build-appimage.sh
```

The result is `target/appimage/htlx-x86_64.AppImage`. Run it with no arguments
to open the dashboard, or pass a CLI command such as
`./htlx-x86_64.AppImage doctor`. It bundles `htlx`, `htlxd` and
`htlx-settings`; GTK 4 and libadwaita are expected on the system, as in the
runtime packages below. The AppImage workflow builds and uploads the same file
from CI.

From source on any distribution:

```sh
cargo build --release
sudo install -m755 target/release/{htlx,htlxd,htlx-settings} /usr/local/bin/
htlx binds install
```

Runtime packages, by utility:

| Utility | Package |
| --- | --- |
| Color Picker, Screen Ruler, Text Extractor, ZoomIt | `grim` |
| Clipboard (picker, plain paste, OCR result) | `wl-clipboard` |
| Paste as Plain Text, Quick Accent, Keyboard Manager | `wtype` |
| Text Extractor | `tesseract` + a language pack |
| Preview Pane (PDF) | `poppler` |
| Video Conference Mute (microphone) | `wireplumber` |
| ZoomIt (recording) | `wf-recorder` |
| Keyboard Manager (true remaps) | `keyd` |

The click highlighter and Quick Accent read `/dev/input`, which needs
`sudo usermod -aG input $USER` and a fresh login. Nothing else needs a group.

## First five minutes

```sh
htlx status              # config, daemon and Hyprland state
htlx status --json       # the same, one JSON line for scripts
htlx status --waybar     # the same, as a Waybar custom module (data/integrations)
htlx doctor              # check the setup; a failing check names its fix
htlx-settings            # the dashboard: switch utilities on
htlx binds check         # validate shortcuts, find collisions
htlx                     # list every utility
```

Then, from any window:

```
Super+T              pin the focused window above everything
Super+Shift+C        pick a colour from the screen
Super+R              launcher: apps, windows, files, = 2+2, > command
Super+Shift+R        measure anything on screen, snapping to edges
Super+/              every shortcut that works right now
```

## Keybinds

`htlx binds install` picks the format the running Hyprland reads:

* **Lua config (Hyprland 0.55+, Omarchy 4).** When `~/.config/hypr/hyprland.lua`
  exists (`$XDG_CONFIG_HOME` is respected), HTLX writes
  `~/.config/hypr/htlx.lua` with plain `hl.bind("SUPER + SHIFT + Z",
  hl.dsp.exec_cmd("htlx fancy-zones"), { description = "htlx: fancy-zones" })`
  calls, and appends one block to the end of `hyprland.lua`:

  ```lua
  -- >>> htlx >>>
  -- HyprToys keybinds, managed by `htlx binds install` (`htlx binds remove` takes this out)
  require("hypr.htlx")
  -- <<< htlx <<<
  ```

  `require("hypr.htlx")` is used when `hyprland.lua` follows Omarchy's
  `require("hypr.<name>")` convention; otherwise the block uses
  `dofile(os.getenv("HOME") .. "/.config/hypr/htlx.lua")`. The first time the
  block is added, the original is kept as `hyprland.lua.htlx-backup`.
  Installing again only rewrites `htlx.lua`.

  HTLX never unbinds anything. A shortcut that Hyprland already uses (read live
  from `hyprctl binds -j`) is left out of `htlx.lua` with a warning, so Omarchy's
  defaults keep working; change it in the dashboard, or run
  `htlx binds install --force` to bind it anyway (both actions then fire).
  After writing, HTLX runs `hyprctl reload` and prints `hyprctl configerrors`
  if there are any. If another Lua file in `~/.config/hypr` already binds
  `htlx` commands, install warns: remove those lines, or every shortcut fires
  twice. A leftover `htlx.conf` from an older install is ignored by Hyprland's
  Lua config and can be deleted.

* **hyprlang (`hyprland.conf`, before 0.55).** HTLX writes
  `~/.config/hypr/htlx.conf` and adds `source = ~/.config/hypr/htlx.conf` to
  `hyprland.conf`.

From the AppImage, the binds call the AppImage itself, so run
`htlx binds install` again after moving or replacing it.
`htlx binds remove` (or `uninstall`) takes out both the fragment and the line
that loads it. Examples of both files are in `data/hypr/`.

## Backing up the configuration

```sh
htlx config export ~/htlx-config.toml            # save the current setup
htlx config export ~/htlx-config.toml --force    # overwrite an earlier copy
htlx config import ~/htlx-config.toml            # restore it on this machine
```

`export` refuses to overwrite an existing file unless `--force` is given.
`import` validates the file before changing anything, then replaces
`~/.config/htlx/config.toml`, reinstalls the keybind fragment and reloads the
daemon; an invalid file leaves the current configuration untouched.

## The 22 utilities

| Utility | What it does | Maturity |
| --- | --- | --- |
| Always On Top | Pin the focused window above all others | stable |
| Awake | Block idle and sleep, optionally through the lid | stable |
| Color Picker | HEX, RGB, HSL, HSV, CMYK with a pixel magnifier | stable |
| FancyZones | Per-monitor window layouts, a layout editor and drag-to-snap | beta |
| Preview Pane | SVG, Markdown, PDF, images, text | stable |
| File Locksmith | Which processes hold a file open | stable |
| Host File Editor | Parsed, validated `/etc/hosts` editing with backups | stable |
| Image Resizer | Batch resize and convert, from the shell or the file manager | stable |
| Keyboard Manager | Remaps through keyd or Hyprland, from one table | beta |
| Mouse Utilities | Find my mouse, click highlighter, crosshairs, cursor hide | beta |
| Mouse Without Borders | Share one keyboard and mouse across two machines | experimental |
| Paste as Plain Text | Strip formatting, then paste | stable |
| HyprRename | Batch rename with regex, preview and undo | stable |
| HTLX Run | Launcher: apps, windows, files, calculator, shell | stable |
| Quick Accent | Accented characters by picker or long press | experimental |
| Registry Preview | Preview, diff and apply dconf settings | beta |
| Screen Ruler | Measure on screen with edge snapping | stable |
| Shortcut Guide | Overlay of the shortcuts that work right now | stable |
| Text Extractor | OCR any region to the clipboard | beta |
| Video Conference Mute | Microphone and camera in one keystroke | beta |
| ZoomIt | Zoom, annotate, record | beta |
| Clipboard History | Keep copied text and images, paste any of them back | beta |

`docs/MODULES.md` documents every option, every deliberate deviation from the
Windows original, and what each maturity label means in practice.

## Layout

```
crates/htlx-core     configuration, module registry, daemon protocol
crates/htlx-hypr     Hyprland IPC, event stream, keybind generation
crates/htlx-input    evdev/uinput through libc (no bindings crate)
crates/htlx-utils    the 22 utilities and the overlay harness
crates/htlxd         the daemon
crates/htlx          the CLI
crates/htlx-settings the GTK4 + libadwaita dashboard
```

`docs/ARCHITECTURE.md` explains the thread model, the socket protocol and the
Wayland constraints behind each design decision.

## Development

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
```

Tests cover the logic that can be checked without a compositor: layout geometry,
shortcut parsing and generation, the launcher's fuzzy matcher and calculator,
hosts parsing and validation, rename planning and undo, colour conversions,
Markdown span extraction, the MWB wire format, and the kernel ABI constants this
code depends on (an ioctl mismatch is a test failure, not a field bug).

CI builds on Arch (the supported environment) and Ubuntu, and builds the
headless crates with no GTK at all.

## Licence

MIT.
