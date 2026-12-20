#!/bin/sh
# Install HTLX from a source checkout.
#
#   ./install.sh                  # /usr/local, keybinds written, daemon enabled
#   ./install.sh --prefix ~/.local
#   ./install.sh --no-keybinds --no-service
#
# Idempotent: running it twice is the same as running it once.
set -eu

PREFIX=/usr/local
WRITE_KEYBINDS=1
ENABLE_SERVICE=1

while [ "$#" -gt 0 ]; do
    case "$1" in
        --prefix) PREFIX=${2:?--prefix needs a path}; shift 2 ;;
        --prefix=*) PREFIX=${1#*=}; shift ;;
        --no-keybinds) WRITE_KEYBINDS=0; shift ;;
        --no-service) ENABLE_SERVICE=0; shift ;;
        -h|--help)
            sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
    esac
done

here=$(cd "$(dirname "$0")" && pwd)
BINDIR=$PREFIX/bin

if ! command -v cargo >/dev/null 2>&1; then
    echo "install.sh: cargo is required to build HTLX" >&2
    exit 1
fi

echo "Building (this takes a few minutes the first time)…"
cargo build --release --locked

echo "Installing into $BINDIR"
install -d "$BINDIR"
for binary in htlx htlxd htlx-settings; do
    install -m 755 "$here/target/release/$binary" "$BINDIR/$binary"
done

echo "Installing desktop entries"
install -d "$PREFIX/share/applications"
install -m 644 "$here/data/applications/htlx-settings.desktop" "$PREFIX/share/applications/"
install -m 644 "$here/data/applications/htlx-resize.desktop" "$PREFIX/share/applications/"

if [ "$ENABLE_SERVICE" = 1 ] && command -v systemctl >/dev/null 2>&1; then
    unit_dir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    if [ -d "$unit_dir" ] || install -d "$unit_dir"; then
        echo "Installing the user service"
        # The unit hard-codes /usr/bin; rewrite it for a custom prefix.
        sed "s#/usr/bin#$BINDIR#g" "$here/data/systemd/htlxd.service" > "$unit_dir/htlxd.service"
        systemctl --user daemon-reload || true
        systemctl --user enable htlxd.service || true
    fi
fi

if [ "$WRITE_KEYBINDS" = 1 ]; then
    echo "Writing the Hyprland keybind fragment"
    if ! "$BINDIR/htlx" binds install; then
        echo "install.sh: keybinds were not written; run '$BINDIR/htlx binds install' yourself" >&2
    fi
fi

cat <<EOF

HTLX is installed.

  htlx                  list the utilities
  htlx status           configuration, daemon and Hyprland state
  htlx-settings         open the dashboard
  htlx binds check      validate shortcuts and find collisions

Optional packages, by utility:
  grim wl-clipboard          colour picker, ruler, OCR, annotations
  tesseract                  text extractor
  poppler                    PDF preview
  wtype                      paste as plain text, Quick Accent
  wireplumber                microphone mute
  wf-recorder                screen recording
  keyd                       true key remapping

Add yourself to the input group for the click highlighter and Quick Accent:
  sudo usermod -aG input \$USER    (then log in again)

Start the daemon now, or let it start with your next session:
  systemctl --user start htlxd
EOF
