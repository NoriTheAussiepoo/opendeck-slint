#!/usr/bin/env bash
# Build a release of OpenDeck for Linux and pack it into dist/OpenDeck-<version>-linux-<arch>.tar.gz.
# The archive holds a filesystem tree to extract at / (or a prefix): the program and its files in
# usr/lib/OpenDeck, a usr/bin/opendeck symlink, desktop entry, icon, AppStream metadata and udev rules.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
crate="$root/src-tauri"
(cd "$crate" && cargo build --release --locked)

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$crate/Cargo.toml" | head -n1)"
arch="$(uname -m)"
release="${CARGO_TARGET_DIR:-$crate/target}/release"

stage="$root/dist/OpenDeck-$version-linux-$arch"
rm -rf "$stage"
lib="$stage/usr/lib/OpenDeck"
mkdir -p "$lib" "$stage/usr/bin" "$stage/usr/share/applications" "$stage/usr/share/icons/hicolor/512x512/apps" \
	"$stage/usr/share/metainfo" "$stage/etc/udev/rules.d"

install -m755 "$release/opendeck" "$release/opendeck-webview" "$lib/"
cp -r "$crate/target/plugins" "$lib/plugins"
cp -r "$root/static/fonts" "$lib/fonts"
ln -s ../lib/OpenDeck/opendeck "$stage/usr/bin/opendeck"
install -m644 "$crate/bundle/opendeck.desktop" "$stage/usr/share/applications/opendeck.desktop"
install -m644 "$crate/icons/icon.png" "$stage/usr/share/icons/hicolor/512x512/apps/opendeck.png"
install -m644 "$crate/bundle/opendeck.metainfo.xml" "$stage/usr/share/metainfo/opendeck.metainfo.xml"
install -m644 "$crate/bundle/40-streamdeck.rules" "$stage/etc/udev/rules.d/40-streamdeck.rules"

tar -C "$root/dist" -czf "$stage.tar.gz" "$(basename "$stage")"
echo "Packed $stage.tar.gz"
