#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_SRC="$REPO_ROOT/target/release/scriba"
BIN_DST="$HOME/.local/bin/scriba"
ICON_SRC="$REPO_ROOT/assets/icons/hicolor"
ICON_DST="$HOME/.local/share/icons/hicolor"
DESKTOP_SRC="$REPO_ROOT/assets/desktop/io.github.scriba.Scriba.desktop"
DESKTOP_DST="$HOME/.local/share/applications/io.github.scriba.Scriba.desktop"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "Release binary not found at $BIN_SRC — run: cargo build --release -p scriba-app" >&2
    exit 1
fi

mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$ICON_DST"

if [[ "${1:-}" == "--symlink" ]]; then
    ln -sf "$BIN_SRC" "$BIN_DST"
else
    install -m 755 "$BIN_SRC" "$BIN_DST"
fi

for size_dir in "$ICON_SRC"/*/apps; do
    size="$(basename "$(dirname "$size_dir")")"
    mkdir -p "$ICON_DST/$size/apps"
    install -m 644 "$size_dir/io.github.scriba.Scriba.png" "$ICON_DST/$size/apps/io.github.scriba.Scriba.png"
done

sed "s|^Exec=scriba |Exec=$BIN_DST |" "$DESKTOP_SRC" > "$DESKTOP_DST"
chmod 644 "$DESKTOP_DST"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_DST" >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi

echo "Installed Scriba binary ($BIN_DST), hicolor icons, and desktop entry ($DESKTOP_DST)."
