# Maintainer: HTLX contributors
pkgname=htlx
pkgver=0.1.0
pkgrel=1
pkgdesc="HyprToys for Linux: a settings dashboard, a daemon and 22 utilities with Hyprland integration"
arch=('x86_64' 'aarch64')
url="https://github.com/htlx-linux/htlx"
license=('MIT')
depends=(
    'gcc-libs'
    'glibc'
    'gtk4'
    'libadwaita'
    'systemd'
    'hyprland'
    'grim'
    'wl-clipboard'
)
makedepends=('cargo' 'rust')
optdepends=(
    'tesseract: Text Extractor (OCR)'
    'tesseract-data-eng: English OCR data'
    'poppler: PDF previews and pdftoppm'
    'wtype: paste as plain text, Quick Accent, Keyboard Manager'
    'wireplumber: microphone mute'
    'wf-recorder: ZoomIt screen recording'
    'keyd: true key remapping (Keyboard Manager)'
    'nautilus: file-manager context menu scripts'
    'yazi: preview integration'
    'zenity: resize dialog from the file manager'
    'xdg-desktop-portal-hyprland: file choosers for the dashboard'
)
provides=('htlx')
# No vendored dependencies: cargo fetches them during build().
source=("$pkgname-$pkgver.tar.gz")
sha256sums=('SKIP')

prepare() {
    cd "$pkgname-$pkgver"
}

build() {
    cd "$pkgname-$pkgver"
    # Cargo needs the network for the first resolve; run `makepkg` with
    # network access, or vendor the crates and add --offline here.
    cargo build --release --frozen 2>/dev/null || cargo build --release
}

package() {
    cd "$pkgname-$pkgver"

    install -Dm755 target/release/htlx "$pkgdir/usr/bin/htlx"
    install -Dm755 target/release/htlxd "$pkgdir/usr/bin/htlxd"
    install -Dm755 target/release/htlx-settings "$pkgdir/usr/bin/htlx-settings"

    install -Dm644 data/applications/htlx-settings.desktop \
        "$pkgdir/usr/share/applications/htlx-settings.desktop"
    install -Dm644 data/applications/htlx-resize.desktop \
        "$pkgdir/usr/share/applications/htlx-resize.desktop"

    install -Dm644 data/systemd/htlxd.service \
        "$pkgdir/usr/lib/systemd/user/htlxd.service"

    install -Dm644 data/hypr/htlx.conf.example \
        "$pkgdir/usr/share/doc/$pkgname/htlx.conf.example"
    install -Dm644 data/hypr/htlx.lua.example \
        "$pkgdir/usr/share/doc/$pkgname/htlx.lua.example"

    install -Dm755 data/integrations/nautilus-htlx-resize.sh \
        "$pkgdir/usr/share/$pkgname/nautilus-htlx-resize.sh"
    install -Dm755 data/integrations/yazi-htlx-preview.sh \
        "$pkgdir/usr/share/$pkgname/yazi-htlx-preview.sh"
    install -Dm644 data/integrations/waybar-htlx-status.jsonc \
        "$pkgdir/usr/share/$pkgname/waybar-htlx-status.jsonc"

    install -Dm644 README.md "$pkgdir/usr/share/doc/$pkgname/README.md"
    install -Dm644 docs/MODULES.md "$pkgdir/usr/share/doc/$pkgname/MODULES.md"
    install -Dm644 docs/ARCHITECTURE.md "$pkgdir/usr/share/doc/$pkgname/ARCHITECTURE.md"
}
