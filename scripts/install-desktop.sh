#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${XDG_DATA_HOME:-}" && "${XDG_DATA_HOME}" == /* ]]; then
    DATA_HOME="$XDG_DATA_HOME"
else
    DATA_HOME="$HOME/.local/share"
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_SRC="$REPO_ROOT/target/release/scriba"
BIN_DST="$HOME/.local/bin/scriba"
ICON_SRC="$REPO_ROOT/assets/icons/hicolor"
ICON_DST="$DATA_HOME/icons/hicolor"
DESKTOP_SRC="$REPO_ROOT/assets/desktop/io.github.scriba.Scriba.desktop"
DESKTOP_DIR="$DATA_HOME/applications"
DESKTOP_DST="$DESKTOP_DIR/io.github.scriba.Scriba.desktop"
DBUS_SRC="$REPO_ROOT/assets/desktop/org.freedesktop.FileManager1.service"
DBUS_DIR="$DATA_HOME/dbus-1/services"
DBUS_DST="$DBUS_DIR/org.freedesktop.FileManager1.service"

USE_SYMLINK=false
SET_DEFAULT=false
RESTORE_NAUTILUS=false

for arg in "$@"; do
    case "$arg" in
        --symlink) USE_SYMLINK=true ;;
        --set-default) SET_DEFAULT=true ;;
        --restore-nautilus) RESTORE_NAUTILUS=true ;;
        -h|--help)
            echo "Usage: install-desktop.sh [--symlink] [--set-default | --restore-nautilus]"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

if [[ "$SET_DEFAULT" == "true" && "$RESTORE_NAUTILUS" == "true" ]]; then
    echo "Error: --set-default and --restore-nautilus are mutually exclusive." >&2
    exit 1
fi

rewrite_exec_line() {
    local src="$1"
    local dst="$2"
    local match_exact="$3"
    local replacement="$4"
    local line
    while IFS= read -r line || [[ -n "$line" ]]; do
        if [[ "$line" == "$match_exact" ]]; then
            printf '%s\n' "$replacement"
        else
            printf '%s\n' "$line"
        fi
    done < "$src" > "$dst"
}

reload_dbus_config() {
    if command -v busctl >/dev/null 2>&1; then
        busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null 2>&1 || true
    fi
}

if [[ "$RESTORE_NAUTILUS" == "true" ]]; then
    if ! command -v xdg-mime >/dev/null 2>&1; then
        echo "Error: xdg-mime is required for --restore-nautilus." >&2
        exit 1
    fi
    xdg-mime default org.gnome.Nautilus.desktop inode/directory
    rm -f "$DBUS_DST"
    reload_dbus_config
    echo "Restored GNOME Files (org.gnome.Nautilus.desktop) as default and removed $DBUS_DST."
    exit 0
fi

if [[ ! -x "$BIN_SRC" ]]; then
    echo "Release binary not found at $BIN_SRC — run: cargo build --release -p scriba-app" >&2
    exit 1
fi

mkdir -p "$HOME/.local/bin" "$DESKTOP_DIR" "$ICON_DST"

if [[ "$USE_SYMLINK" == "true" ]]; then
    ln -sf "$BIN_SRC" "$BIN_DST"
else
    install -m 755 "$BIN_SRC" "$BIN_DST"
fi

shopt -s nullglob
for size_dir in "$ICON_SRC"/*/apps; do
    icon_file="$size_dir/io.github.scriba.Scriba.png"
    [[ -f "$icon_file" ]] || continue
    size="$(basename "$(dirname "$size_dir")")"
    mkdir -p "$ICON_DST/$size/apps"
    install -m 644 "$icon_file" "$ICON_DST/$size/apps/io.github.scriba.Scriba.png"
done
shopt -u nullglob

rewrite_exec_line "$DESKTOP_SRC" "$DESKTOP_DST" "Exec=scriba %U" "Exec=$BIN_DST %U"
chmod 644 "$DESKTOP_DST"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_DST" >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
fi

echo "Installed Scriba binary ($BIN_DST), hicolor icons, and desktop entry ($DESKTOP_DST)."

if [[ "$SET_DEFAULT" == "true" ]]; then
    if ! command -v xdg-mime >/dev/null 2>&1; then
        echo "Error: xdg-mime is required for --set-default." >&2
        exit 1
    fi
    mkdir -p "$DBUS_DIR"
    rewrite_exec_line "$DBUS_SRC" "$DBUS_DST" "Exec=scriba" "Exec=$BIN_DST"
    chmod 644 "$DBUS_DST"
    reload_dbus_config
    xdg-mime default io.github.scriba.Scriba.desktop inode/directory
    echo "Set Scriba as default handler for inode/directory and installed $DBUS_DST."
fi
