#!/bin/sh
# Build HTLX and pack it as an AppImage.
#
# The AppDir bundles htlx, htlxd and htlx-settings plus the example
# configuration, desktop entries and integration scripts. GTK 4 and
# libadwaita are expected from the system, as in the documented package
# dependencies.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

outdir=${OUTDIR:-"$root/target/appimage"}
appdir="$outdir/AppDir"
output=${OUT:-"$outdir/htlx-x86_64.AppImage"}

cargo build --release --workspace --message-format=short

rm -rf "$appdir"
mkdir -p \
    "$appdir/usr/bin" \
    "$appdir/usr/share/applications" \
    "$appdir/usr/share/icons/hicolor/256x256/apps" \
    "$appdir/usr/share/doc/htlx" \
    "$appdir/usr/share/hypr" \
    "$appdir/usr/share/htlx/integrations" \
    "$appdir/usr/share/systemd/user"

install -m755 target/release/htlx target/release/htlxd target/release/htlx-settings "$appdir/usr/bin/"
install -m755 packaging/AppRun "$appdir/AppRun"
install -m644 packaging/htlx.desktop "$appdir/htlx.desktop"
install -m644 packaging/htlx.desktop "$appdir/usr/share/applications/htlx.desktop"
install -m644 data/applications/htlx-settings.desktop "$appdir/usr/share/applications/htlx-settings.desktop"
install -m644 data/applications/htlx-resize.desktop "$appdir/usr/share/applications/htlx-resize.desktop"
install -m644 data/hypr/htlx.conf.example "$appdir/usr/share/hypr/htlx.conf.example"
install -m644 data/hypr/htlx.lua.example "$appdir/usr/share/hypr/htlx.lua.example"
install -m644 data/systemd/htlxd.service "$appdir/usr/share/systemd/user/htlxd.service"
install -m755 data/integrations/nautilus-htlx-resize.sh data/integrations/yazi-htlx-preview.sh "$appdir/usr/share/htlx/integrations/"
install -m644 data/integrations/waybar-htlx-status.jsonc "$appdir/usr/share/htlx/integrations/"
install -m644 README.md docs/MODULES.md docs/ARCHITECTURE.md "$appdir/usr/share/doc/htlx/"

if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 256 -h 256 packaging/htlx.svg -o "$appdir/htlx.png"
elif command -v magick >/dev/null 2>&1; then
    magick -background none packaging/htlx.svg -resize 256x256 "$appdir/htlx.png"
elif command -v convert >/dev/null 2>&1; then
    convert -background none packaging/htlx.svg -resize 256x256 "$appdir/htlx.png"
else
    echo "build-appimage.sh: need rsvg-convert or ImageMagick to render packaging/htlx.svg" >&2
    exit 1
fi
install -m644 "$appdir/htlx.png" "$appdir/usr/share/icons/hicolor/256x256/apps/htlx.png"

tool=${APPIMAGETOOL:-"$outdir/appimagetool-x86_64.AppImage"}
if [ ! -x "$tool" ]; then
    mkdir -p "$(dirname "$tool")"
    curl -fsSL -o "$tool" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
    chmod +x "$tool"
fi

# Run appimagetool without FUSE, which is absent on many build hosts.
rm -rf "$outdir/squashfs-root"
(cd "$outdir" && "$tool" --appimage-extract >/dev/null)
version=$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' Cargo.toml | head -n 1)
ARCH=x86_64 VERSION="${version:-0.1.0}" \
    "$outdir/squashfs-root/AppRun" --no-appstream "$appdir" "$output"
rm -rf "$outdir/squashfs-root"
echo "Wrote $output"
