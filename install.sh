#!/bin/sh
# Installs Teleshelf for this user only. Nothing needs root.
#   ./install.sh            install or update
#   ./install.sh --update   the same, but leaves a running one alone: it starts
#                           again by itself
#   ./install.sh --remove   take it off again (your shelf stays as it is)
set -eu
cd "$(dirname "$0")"
bin="$HOME/.local/bin/teleshelf"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
app="$data/applications/teleshelf.desktop"
menus="$data/kio/servicemenus"
icons="$data/icons/hicolor"

stop() {
    # Lets a running one finish its work and unmount its folder.
    [ -x "$bin" ] || return 0
    "$bin" --quit 2>/dev/null || true
    n=0
    while pgrep -u "$(id -u)" -xf "$bin.*" >/dev/null 2>&1 && [ $n -lt 40 ]; do sleep 0.5; n=$((n + 1)); done
}

if [ "${1:-}" = "--remove" ]; then
    stop
    rm -f "$bin" "$app" "$menus/send-to-teleshelf.desktop" "$menus/back-up-with-teleshelf.desktop" "$icons/256x256/apps/teleshelf.png" "$icons/scalable/apps/teleshelf.svg" "$config/autostart/teleshelf.desktop"
    # The empty folder the shelf was shown in. It's read-only on purpose.
    at=$(sed -n 's/^ *"folder": "\(.*\)",*$/\1/p' "$config/teleshelf/settings.json" 2>/dev/null || true)
    if [ -n "$at" ] && [ -d "$at" ] && ! mountpoint -q "$at"; then
        chmod u+w "$at"
        rm -f "$at/Start Teleshelf to see your files.txt"
        rmdir "$at" 2>/dev/null || true
    fi
    echo "Teleshelf is gone. Your settings are still in $config/teleshelf and $data/teleshelf."
    exit 0
fi

# A finished program beside this file is used; else it's built here.
if [ -x ./teleshelf ]; then
    new=./teleshelf
else
    command -v cargo >/dev/null || { echo "There's no finished program here, and cargo (Rust) isn't installed to build one."; exit 1; }
    cargo build --release --bin teleshelf
    new="${CARGO_TARGET_DIR:-target}/release/teleshelf"
fi

[ "${1:-}" = "--update" ] || stop
mkdir -p "$(dirname "$bin")" "$(dirname "$app")" "$icons/256x256/apps" "$icons/scalable/apps"
install -m 755 "$new" "$bin.new" && mv "$bin.new" "$bin"
sed "s|@BIN@|$bin|" packaging/teleshelf.desktop > "$app"
install -m 644 assets/teleshelf-256.png "$icons/256x256/apps/teleshelf.png"
install -m 644 assets/teleshelf.svg "$icons/scalable/apps/teleshelf.svg"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$(dirname "$app")" || true
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true

echo "Teleshelf is installed. Start it from the menu, or with: $bin"
command -v fusermount3 >/dev/null || echo "Note: without the package 'fuse3' the shelf can't be shown as a folder."
command -v ffmpeg >/dev/null || echo "Note: without 'ffmpeg' there are no previews of videos."
