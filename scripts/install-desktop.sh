#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${XDG_DATA_HOME:-}" && "${XDG_DATA_HOME}" == /* ]]; then
    DATA_HOME="$XDG_DATA_HOME"
else
    DATA_HOME="$HOME/.local/share"
fi

if [[ -n "${XDG_CONFIG_HOME:-}" && "${XDG_CONFIG_HOME}" == /* ]]; then
    CONFIG_HOME="$XDG_CONFIG_HOME"
else
    CONFIG_HOME="$HOME/.config"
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
PORTAL_SRC="$REPO_ROOT/assets/desktop/scriba.portal"
PORTAL_DBUS_SRC="$REPO_ROOT/assets/desktop/org.freedesktop.impl.portal.desktop.scriba.service"
PORTAL_DBUS_DST="$DBUS_DIR/org.freedesktop.impl.portal.desktop.scriba.service"
PORTAL_DIR="$DATA_HOME/xdg-desktop-portal/portals"
PORTAL_DROPIN_DIR="$CONFIG_HOME/systemd/user/xdg-desktop-portal.service.d"
PORTAL_DROPIN="$PORTAL_DROPIN_DIR/scriba.conf"
PORTAL_CONF_DIR="$CONFIG_HOME/xdg-desktop-portal"
PORTAL_CONF="$PORTAL_CONF_DIR/portals.conf"

USE_SYMLINK=false
SET_DEFAULT=false
RESTORE_NAUTILUS=false
ENABLE_FILE_CHOOSER=false
DISABLE_FILE_CHOOSER=false

for arg in "$@"; do
    case "$arg" in
        --symlink) USE_SYMLINK=true ;;
        --set-default) SET_DEFAULT=true ;;
        --restore-nautilus) RESTORE_NAUTILUS=true ;;
        --enable-file-chooser) ENABLE_FILE_CHOOSER=true ;;
        --disable-file-chooser) DISABLE_FILE_CHOOSER=true ;;
        -h|--help)
            echo "Usage: install-desktop.sh [--symlink] [--set-default | --restore-nautilus] [--enable-file-chooser | --disable-file-chooser]"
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
if [[ "$ENABLE_FILE_CHOOSER" == "true" && "$DISABLE_FILE_CHOOSER" == "true" ]]; then
    echo "Error: --enable-file-chooser and --disable-file-chooser are mutually exclusive." >&2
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

restart_portal_service() {
    pkill -f '[s]criba --portal-filechooser' >/dev/null 2>&1 || true
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
        systemctl --user restart xdg-desktop-portal >/dev/null 2>&1 || true
    fi
}

disable_file_chooser() {
    rm -f "$PORTAL_DBUS_DST" "$PORTAL_DROPIN"
    rm -rf "$PORTAL_DIR"
    rmdir "$PORTAL_DROPIN_DIR" >/dev/null 2>&1 || true
    if [[ -f "$PORTAL_CONF" ]]; then
        if grep -q '^# Managed by Scriba$' "$PORTAL_CONF"; then
            rm -f "$PORTAL_CONF"
        else
            local tmp_conf
            tmp_conf="$(mktemp)"
            grep -v '^org\.freedesktop\.impl\.portal\.FileChooser=scriba;$' "$PORTAL_CONF" > "$tmp_conf" || true
            mv "$tmp_conf" "$PORTAL_CONF"
        fi
    fi
    reload_dbus_config
    restart_portal_service
    echo "Disabled Scriba FileChooser portal backend and restarted xdg-desktop-portal."
}

if [[ "$RESTORE_NAUTILUS" == "true" ]]; then
    if ! command -v xdg-mime >/dev/null 2>&1; then
        echo "Error: xdg-mime is required for --restore-nautilus." >&2
        exit 1
    fi
    xdg-mime default org.gnome.Nautilus.desktop inode/directory
    rm -f "$DBUS_DST"
    reload_dbus_config
    if [[ -f "$PORTAL_DBUS_DST" || -f "$PORTAL_DROPIN" ]]; then
        disable_file_chooser
    fi
    echo "Restored GNOME Files (org.gnome.Nautilus.desktop) as default and removed $DBUS_DST."
    exit 0
fi

if [[ "$DISABLE_FILE_CHOOSER" == "true" && "$SET_DEFAULT" == "false" && "$ENABLE_FILE_CHOOSER" == "false" ]]; then
    disable_file_chooser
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

if [[ "$ENABLE_FILE_CHOOSER" == "true" ]]; then
    mkdir -p "$DBUS_DIR" "$PORTAL_DIR" "$PORTAL_DROPIN_DIR" "$PORTAL_CONF_DIR"
    rewrite_exec_line "$PORTAL_DBUS_SRC" "$PORTAL_DBUS_DST" "Exec=scriba --portal-filechooser" "Exec=$BIN_DST --portal-filechooser"
    chmod 644 "$PORTAL_DBUS_DST"

    # Mirror system .portal files so GNOME Screenshot/ScreenCast/Settings/Secret keep working.
    shopt -s nullglob
    for sys_portal in /usr/share/xdg-desktop-portal/portals/*.portal; do
        base="$(basename "$sys_portal")"
        [[ "$base" == "scriba.portal" ]] && continue
        ln -sf "$sys_portal" "$PORTAL_DIR/$base"
    done
    shopt -u nullglob
    install -m 644 "$PORTAL_SRC" "$PORTAL_DIR/scriba.portal"

    printf '[Service]\nEnvironment=XDG_DESKTOP_PORTAL_DIR=%s\n' "$PORTAL_DIR" > "$PORTAL_DROPIN"
    chmod 644 "$PORTAL_DROPIN"

    if [[ ! -f "$PORTAL_CONF" ]] || grep -q '^# Managed by Scriba$' "$PORTAL_CONF"; then
        cat > "$PORTAL_CONF" <<'EOF'
# Managed by Scriba
[preferred]
default=gnome;gtk;
org.freedesktop.impl.portal.Secret=gnome-keyring;
org.freedesktop.impl.portal.FileChooser=scriba;
EOF
    elif ! grep -q '^org\.freedesktop\.impl\.portal\.FileChooser=scriba;$' "$PORTAL_CONF"; then
        if grep -q '^org\.freedesktop\.impl\.portal\.FileChooser=' "$PORTAL_CONF"; then
            tmp_conf="$(mktemp)"
            while IFS= read -r line || [[ -n "$line" ]]; do
                if [[ "$line" == org.freedesktop.impl.portal.FileChooser=* ]]; then
                    printf 'org.freedesktop.impl.portal.FileChooser=scriba;\n'
                else
                    printf '%s\n' "$line"
                fi
            done < "$PORTAL_CONF" > "$tmp_conf"
            mv "$tmp_conf" "$PORTAL_CONF"
        else
            printf 'org.freedesktop.impl.portal.FileChooser=scriba;\n' >> "$PORTAL_CONF"
        fi
    fi

    ln -sf "$PORTAL_CONF" "$PORTAL_DIR/portals.conf"

    reload_dbus_config
    restart_portal_service
    echo "Enabled Scriba FileChooser portal backend (user-local, reversible with --disable-file-chooser)."
fi
