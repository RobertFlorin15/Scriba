# Scriba

**Scriba** (*Latin: scribe, clerk*) is a high-performance, GPU-accelerated Linux file manager written in **Rust** with **GPUI** (`0.3`), combining Zed-style dense power-user ergonomics with native **Ubuntu / GNOME (Wayland & X11)** desktop integration.

## Features

- **120Hz+ Virtualized Views:** GPUI `uniform_list` List and Grid views with progressive streaming enumeration (`256` -> `2,048` batch sizes) and off-thread sorting/filtering for 50,000+ file directories.
- **Zed-Style Dense UI:** 26px compact rows, crisp 1px dividers, monospace metadata columns, Dark & Light themes with live GNOME portal color-scheme sync (`org.freedesktop.portal.Settings`).
- **Power-User Ergonomics:** Multi-tab browsing, Dual-Pane split view (`Ctrl+\` / `F3`), clickable breadcrumb + `Ctrl+L` editable URI bar, instant fuzzy finder (`Ctrl+P`, `nucleo-matcher`), Command Palette (`Ctrl+Shift+P`), live directory filter (`/`), quick-preview pane (`F4`), and Vim + desktop keybindings.
- **Async Operations Queue:** Linux fast-path copy (`ioctl_ficlone` reflink -> `copy_file_range` -> buffered fallback), pause/resume/cancel drawer, interactive conflict resolution modal (`Overwrite`, `Skip`, `Keep Both`, `Apply All`), and safe `.zip`/`.tar`/`.tar.gz`/`.tgz` extraction (`Ctrl+E`).
- **Nautilus-Level Linux Integration:**
  - **GVfs (`gio` headless worker):** `smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`, `admin://` (Polkit) running on a dedicated `glib::MainContext` thread with non-blocking `gio::MountOperation` auth modal; `file://` uses the zero-GLib `LocalFsProvider` fast-path.
  - **UDisks2 + LUKS (`zbus`):** Real-time removable drive/partition listing, mount, unmount, safe eject, and encrypted LUKS passphrase unlock alongside `gio::VolumeMonitor` network/MTP mounts.
  - **XDG Compliance:** Full Freedesktop Trash 1.0 (`~/.local/share/Trash` + per-mount `.Trash-$UID`, `.trashinfo`, `trash:///`, restore, empty), MIME detection & `gio::AppInfo` ("Open With..." + Set Default), shared Freedesktop thumbnail cache (`~/.cache/thumbnails/{normal,large}` with MD5 URI + PNG `tEXt` validation and `bwrap`-sandboxed `/usr/share/thumbnailers/`), `~/.config/user-dirs.dirs`, and live `~/.config/gtk-3.0/bookmarks` sync.
  - **Desktop Interop:** `x-special/gnome-copied-files` + `text/uri-list` clipboard interop (Wayland Mutter & X11), external Drag-and-Drop, `notify` (`inotify`) + `gio::FileMonitor` live watching, and `org.freedesktop.FileManager1` D-Bus service.

## Architecture

```text
scriba-app ──▶ scriba-ui ───────────────┐
           ├──▶ scriba-vfs ─────────────┼──▶ scriba-core (pure traits & domain types)
           └──▶ scriba-linux-interop ───┘
```

See [SPEC.md](SPEC.md) for the complete architecture specification and thread model.

## Building & Running

```bash
# Default (Wayland, Ubuntu 26.04 GNOME)
cargo run --release -p scriba-app

# Pass an initial path or URI
cargo run -p scriba-app -- ~/Downloads

# Optional X11 backend (requires libxkbcommon-x11-dev)
cargo build -p scriba-app --features x11
```

## Configuration

Optional TOML config at `~/.config/scriba/config.toml`:

```toml
theme_mode = "auto" # "auto" | "dark" | "light"
show_hidden = false
directories_first = true
default_view = "list" # "list" | "grid"
sidebar_visible = true
preview_visible = false
```

## Keybindings

| Action | Shortcut |
| :--- | :--- |
| Navigate / Parent / Open | `j`/`k`/`Up`/`Down`, `h`/`Backspace`, `l`/`Enter` |
| Multi-Select / Select All | `Space`, `Shift+Up`/`Down`, `Ctrl+Click`, `Ctrl+A` |
| Fuzzy Finder / Command Palette | `Ctrl+P`, `Ctrl+Shift+P` |
| Live Filter / Toggle Hidden | `/`, `Ctrl+H` or `.` |
| Dual-Pane Split / Switch Pane | `Ctrl+\` or `F3`, `Tab` |
| List / Grid / Sidebar / Preview | `Ctrl+1`, `Ctrl+2`, `Ctrl+B`, `F4` |
| Path Bar / Pin Bookmark | `Ctrl+L`, `Ctrl+Shift+D` |
| Tabs | `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab`, `Ctrl+Shift+Tab` |
| Copy / Cut / Paste | `Ctrl+C`, `Ctrl+X`, `Ctrl+V` |
| New Folder / Rename / Extract | `Ctrl+Shift+N`, `F2`, `Ctrl+E` |
| Trash / Permanent Delete | `Delete`, `Shift+Delete` |
| Open With | `Shift+Enter` |

## Testing & Benchmark

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p scriba-vfs -- --ignored --nocapture bench_50k_dir
```
