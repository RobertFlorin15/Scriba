<p align="center">
  <img src="assets/icons/io.github.scriba.Scriba.png" alt="Scriba logo" width="96" />
</p>

<h1 align="center">Scriba</h1>

**Scriba** (*Latin: scribe, clerk*) is a high-performance, GPU-accelerated Linux file manager written in **Rust** with **GPUI** (`0.3`), combining dense, keyboard-first ergonomics with native **Ubuntu / GNOME (Wayland & X11)** desktop integration.

![Rust](https://img.shields.io/badge/Rust-2024%20edition-orange?logo=rust)
![GPUI](https://img.shields.io/badge/UI-GPUI%200.3%20(GPU)-blueviolet)
![Platform](https://img.shields.io/badge/Platform-Ubuntu%20%2F%20GNOME%20(Wayland%20%26%20X11)-E95420?logo=ubuntu)
![License](https://img.shields.io/badge/License-GPL--3.0--or--later-blue)

<p align="center">
  <img src="assets/screenshots/grid-dark.png" alt="Scriba Grid View (Carbon Dark theme)" width="100%" />
</p>

## Screenshots

| Interactive Graph View (`Ctrl+3`) | Dense List View (`Ctrl+2`) |
| :---: | :---: |
| ![Scriba Graph View](assets/screenshots/graph-view.png) | ![Scriba List View](assets/screenshots/list-view.png) |

| Light Theme (`pure-light`) with GNOME System Accent |
| :---: |
| ![Scriba Light Theme](assets/screenshots/light-theme.png) |

> Screenshots captured natively on Ubuntu 26.04.1 LTS (GNOME) with Scriba `0.1.0`. The purple accent color is pulled live from the desktop via the Freedesktop XDG Desktop Portal.

## Benchmarks: Scriba 0.1.0 vs GNOME Files (Nautilus 50.2.2)

All measurements were collected on the same machine with release builds and isolated configuration directories (`XDG_CONFIG_HOME`).

**Test environment**
- **OS / Kernel:** Ubuntu 26.04.1 LTS · Linux `7.0.0-56-generic` (`wayland`)
- **CPU / RAM:** 13th Gen Intel Core i5-13450HX (16 threads) · `14.8 GiB` RAM
- **GPUs:** Intel Raptor Lake-S UHD Graphics · NVIDIA GeForce RTX 5050 Max-Q / Mobile
- **Apps:** `scriba 0.1.0` vs `GNOME nautilus 50.2.2`

### 1. Cold Startup Latency (Launch → First Mapped Window)

Measured on XWayland (`WAYLAND_DISPLAY=""` for Scriba `--features x11`, `GDK_BACKEND=x11` for Nautilus) opening a 50-entry directory, polling X11 toplevel windows every 10 ms (**median of 5 cold runs**, Nautilus stopped with `nautilus -q` between runs):

| Application | Median (ms) | Min (ms) | Max (ms) | Comparison |
| :--- | ---: | ---: | ---: | :--- |
| **Scriba 0.1.0** | **58.0** | 48.3 | 68.7 | **6.7× faster** |
| GNOME Nautilus 50.2.2 | 389.2 | 378.5 | 406.8 | baseline |

### 2. Live GUI Benchmark (Native Wayland)

Both applications were launched natively on Wayland against flat temporary directories of `50`, `10,000`, and `50,000` mixed files + folders (**median of 3 cold runs**). Process metrics are read from `/proc/<pid>/{stat,status,smaps_rollup}` until CPU usage drops below ~1% for 500 ms (minimum wait floor: 1.6 s to ensure initial GPU/compositor frame settles).

| Directory size | Application | Settle time (ms) | Total CPU (ms) | VmRSS (MiB) | PSS (MiB) | Threads |
| ---: | :--- | ---: | ---: | ---: | ---: | ---: |
| 50 entries | Scriba 0.1.0 | 1,975.5 | **260.0** | 190.15 | 116.11 | 62 |
| 50 entries | Nautilus 50.2.2 | **1,610.3** | 350.0 | **171.80** | **71.72** | 19 |
| 10,000 entries | Scriba 0.1.0 | **1,646.7** | **280.0** | **197.53** | 123.38 | 59 |
| 10,000 entries | Nautilus 50.2.2 | 1,888.7 | 990.0 | 216.25 | **116.29** | 19 |
| 50,000 entries | Scriba 0.1.0 | **1,798.8** | **490.0** | **273.95** | 199.77 | 53 |
| 50,000 entries | Nautilus 50.2.2 | 2,501.6 | 1,910.0 | 276.77 | **176.75** | 19 |

**Takeaways**
- At **10,000 entries**, Scriba uses **3.5× less CPU** (`280 ms` vs `990 ms`) and lower VmRSS (`197.5 MiB` vs `216.3 MiB`).
- At **50,000 entries**, Scriba uses **3.9× less CPU** (`490 ms` vs `1,910 ms`) and settles **28% faster** (`1.80 s` vs `2.50 s`).
- On small directories, Nautilus has lower **PSS** (`71.7 MiB` vs `116.1 MiB`) because GTK4, GLib, and Libadwaita shared libraries are already mapped into RAM by GNOME Shell. Scriba includes its own GPU renderer stack (`wgpu` / Vulkan) and worker thread pool (resulting in ~53–62 threads).

### 3. Core VFS Directory Enumeration & Sorting

Direct microbenchmark comparing Scriba's zero-GLib `LocalFsProvider` against the GLib/GIO worker (`GvfsProvider`, using `gio::File::enumerate_children` — the same underlying VFS engine used by Nautilus) on the exact same directories (**median of 5 runs**, 1 warmup):

| Entries | Provider | First batch (ms) | Full enum (ms) | Enum + sort (ms) | Speedup |
| ---: | :--- | ---: | ---: | ---: | ---: |
| 1,000 | **Scriba `LocalFsProvider`** | **0.47** | **1.61** | **1.64** | **6.2×** |
| 1,000 | GLib/GIO (`GvfsProvider`) | 1.81 | 9.95 | 10.12 | baseline |
| 10,000 | **Scriba `LocalFsProvider`** | **0.68** | **13.46** | **13.69** | **7.0×** |
| 10,000 | GLib/GIO (`GvfsProvider`) | 1.85 | 92.84 | 95.29 | baseline |
| 50,000 | **Scriba `LocalFsProvider`** | **0.78** | **64.66** | **66.00** | **7.2×** |
| 50,000 | GLib/GIO (`GvfsProvider`) | 1.87 | 462.35 | 477.99 | baseline |

### 4. Recursive Search & Graph View Scan

| Workload | Strategy / Target | Result | First match (ms) | Total (ms) |
| :--- | :--- | :--- | ---: | ---: |
| Recursive search (`10,000` files + `2,000` noise in `node_modules`/`.git`, query `"needle"`) | **Scriba `search_recursive`** (skips noise dirs) | 10 clean matches | 5.12 | 5.13 |
| Recursive search (same tree) | Naive `fs::read_dir` (scans noise dirs) | 1,010 matches (noisy) | 0.37 | 3.80 |
| Graph View scan (`depth=2`, `max_nodes=220`) | Scriba repository | 18 nodes | — | **0.10** |
| Graph View scan (`depth=2`, `max_nodes=220`) | 10k nested tree | 220 nodes (capped) | — | **0.56** |

### 5. Binary & Dependency Footprint

| Metric | Scriba 0.1.0 | GNOME Nautilus 50.2.2 |
| :--- | ---: | ---: |
| ELF binary size on disk | 56.02 MiB (statically linked Rust + WGPU + GPUI) | 1.38 MiB (dynamically linked) |
| Shared library deps (`ldd`) | **15** | 148 |

Nautilus has a much smaller executable file because its UI, image, and VFS dependencies live across 148 system shared libraries, whereas Scriba bundles most of its Rust stack into a single self-contained binary with only 15 dynamic library links.

### Reproducing Benchmarks

```bash
# VFS microbenchmark (LocalFsProvider vs GLib/GIO, recursive search, graph scan)
cargo run --release -p scriba-vfs --example bench_vfs

# Live GUI benchmark vs Nautilus (native Wayland + optional XWayland startup latency)
cargo build --release -p scriba-app
python3 scripts/benchmark_vs_nautilus.py --scriba ./target/release/scriba
```

To include the X11 cold window-map latency benchmark, pass `--scriba-x11 <path-to-x11-release-binary>` using a Python environment with `python-xlib`.

## Features

- **3 GPU-Accelerated View Modes:**
  - **Grid View (`Ctrl+1`, default):** Zoomable (`Ctrl++` / `Ctrl+-` / `Ctrl+0`), rubber-band marquee drag selection, minimalist outline folders, system MIME icons, and shared Freedesktop image thumbnails.
  - **List View (`Ctrl+2`):** Virtualized 26 px compact rows (`uniform_list`) with progressive streaming (`256` → `2,048` batch sizes), off-thread sorting, and monospace metadata columns.
  - **Interactive Graph View (`Ctrl+3`):** Radial + force-directed tree visualization of the current folder and subfolders with cursor-centered zoom, pan, draggable nodes, neighbor highlighting, category & Git status coloring, smart LOD labels, and floating `Depth (1–3)` / `Files` / `Fit` controls.
- **Themes & Live Desktop Accent:** 4 built-in themes (`carbon-dark`, `slate-dark`, `pure-light`, `paper-light`) with live color-scheme and system accent color synchronization via `org.freedesktop.portal.Settings`.
- **Power-User Ergonomics:** Multi-tab browsing, Dual-Pane split view (`Ctrl+\` / `F3`), clickable breadcrumb + `Ctrl+L` editable URI bar, two-tier live search (type directly to filter current folder + async recursive subfolder matches), fuzzy finder (`Ctrl+P`, `nucleo-matcher`), Command Palette (`Ctrl+Shift+P`), quick-preview pane (`F4`), and smart anti-tarbomb archive extraction on double-click or `Ctrl+E` with auto-highlight.
- **Git, GitHub & Google Drive:** Built-in **Git Inspector (`Ctrl+G`)** with branch switching, staging, commit, push/pull, diffs, and history; native **GitHub (`github://`)** repo browsing, file copy, and full or partial sparse-checkout clone; native **Google Drive (`gdrive://`)** integration (OAuth2 PKCE / GNOME Online Accounts, preview, upload, download, Trash, quota).
- **Async Operations Queue:** Linux fast-path copy (`ioctl_ficlone` reflink → `copy_file_range` → buffered fallback), pause/resume/cancel drawer, and interactive conflict resolution modal (`Overwrite`, `Skip`, `Keep Both`, `Apply All`).
- **Native Ubuntu / GNOME Integration:**
  - **GVfs (`gio` headless worker):** `smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`, `admin://` (Polkit) on a dedicated `glib::MainContext` thread; local `file://` uses the zero-GLib `LocalFsProvider` fast-path.
  - **UDisks2 + LUKS (`zbus`):** Real-time removable drive listing, mount, unmount, safe eject, and encrypted LUKS passphrase unlock.
  - **XDG Compliance:** Full Freedesktop Trash 1.0 (`trash:///`, restore, empty), MIME detection & `gio::AppInfo` ("Open With…" + Set Default), shared thumbnail cache (`~/.cache/thumbnails/{normal,large}`), `~/.config/user-dirs.dirs`, and live `~/.config/gtk-3.0/bookmarks` sync.
  - **Desktop Interop:** `x-special/gnome-copied-files` + `text/uri-list` clipboard interop, external Drag-and-Drop, `notify` (`inotify`) + `gio::FileMonitor` live watching, and `org.freedesktop.FileManager1` D-Bus service.

## Git, GitHub & Google Drive

Scriba treats version control and cloud storage as first-class filesystem views rather than external plugins:

### Built-in Git Inspector (`Ctrl+G`)
- Automatic Git repository detection with a live **branch & dirty-count pill** in the header bar.
- Inline status coloring and badges on files and folders (modified, added, untracked, conflicted, and ignored via `.gitignore`), propagated up to parent folders and mirrored inside Graph View.
- Collapsible right-hand inspector panel with **branch switching & creation**, per-file or bulk **stage/unstage**, colorized unified **diff viewer**, **commit** box, one-click **Pull / Push**, and virtualized **commit history**.

### Native GitHub Integration (`github://`)
- Sign in via an existing `gh` CLI session or personal access token, with your circular profile avatar and account menu in the header bar.
- Browse your repositories, branches, and remote subdirectories directly inside Scriba tabs and split panes.
- Quick-preview remote files (`F4`), copy files straight out of GitHub with `Ctrl+C` (downloaded transparently to your clipboard for pasting locally), and clone either a **Full Repository** or a **Partial Subfolder (sparse-checkout)** from the clone dialog.

### Native Google Drive Integration (`gdrive://`)
- Direct Google Drive REST API v3 client supporting **OAuth2 PKCE loopback sign-in** (with `client_secret.json` auto-parse), **GNOME Online Accounts** detection, and secure token persistence in **GNOME Keyring** with automatic refresh.
- Browse **My Drive**, **Shared with me**, and **Starred** directly in Scriba with live **storage quota** display.
- Quick-preview (`F4`) and download (`Ctrl+C`) including automatic export of Google Docs/Sheets/Slides, upload local files via `Ctrl+V` or external Drag & Drop (multipart upload), and move items to Drive Trash.

## Architecture

```text
scriba-app ──▶ scriba-ui ─────────────────┐
           ├──▶ scriba-vfs ───────────────┼──▶ scriba-core (pure traits & domain types)
           ├──▶ scriba-integrations ──────┤
           └──▶ scriba-linux-interop ─────┘
```

`scriba-ui` stays strictly pure GPUI with zero filesystem, OS, GLib, D-Bus, or HTTP dependencies. See [SPEC.md](SPEC.md) for the full architecture specification and thread model.

## Building & Running

```bash
# Default (Wayland, Ubuntu 26.04 GNOME)
cargo run --release -p scriba-app

# Pass an initial path or URI
cargo run -p scriba-app -- ~/Downloads

# Build release & install launcher + app icons into ~/.local
cargo build --release -p scriba-app
./scripts/install-desktop.sh

# Optional X11 backend (requires libxkbcommon-x11-dev)
cargo build --release -p scriba-app --features x11
```

## Configuration

Optional TOML config at `~/.config/scriba/config.toml`:

```toml
theme_mode = "auto" # "auto" | "carbon-dark" | "slate-dark" | "pure-light" | "paper-light"
show_hidden = false
directories_first = true
default_view = "grid" # "grid" | "list" | "graph"
sidebar_visible = true
preview_visible = false
```

## Keybindings

| Action | Shortcut |
| :--- | :--- |
| Grid / List / Graph View | `Ctrl+1`, `Ctrl+2`, `Ctrl+3` |
| Zoom In / Out / Reset (Grid & Graph) | `Ctrl++`, `Ctrl+-`, `Ctrl+0` |
| Navigate / Parent / Open | Arrow keys, `Backspace` / `Alt+Up`, `Enter` |
| Multi-Select / Select All / Deselect | `Space`, `Shift+Arrows`, `Ctrl+Click`, `Ctrl+A`, `Esc` |
| Live Search (type directly) / Filter | Any character, `/`, `Ctrl+F` |
| Fuzzy Finder / Command Palette | `Ctrl+P`, `Ctrl+Shift+P` |
| Git Inspector / Quick Preview / Sidebar | `Ctrl+G`, `F4`, `Ctrl+B` |
| Dual-Pane Split / Switch Pane | `Ctrl+\` or `F3`, `Tab` |
| Toggle Hidden / Refresh | `Ctrl+H`, `F5` or `Ctrl+R` |
| Path Bar / Pin Bookmark | `Ctrl+L`, `Ctrl+Shift+D` |
| New Window / Tabs | `Ctrl+N`, `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab`, `Ctrl+Shift+Tab` |
| Copy / Cut / Paste | `Ctrl+C`, `Ctrl+X`, `Ctrl+V` |
| New Folder / Rename / Extract | `Ctrl+Shift+N`, `F2`, `Ctrl+E` |
| Trash / Permanent Delete | `Delete`, `Shift+Delete` |
| Open With | `Shift+Enter` |

## Testing

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p scriba-vfs -- --ignored --nocapture bench_50k_dir
```

## License

Scriba is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) for the full license text.

## Trademarks & Disclaimer

Scriba is an independent open-source project built with **GPUI** (`Apache-2.0`). It is not affiliated with, sponsored by, or endorsed by **Zed Industries, Inc.** or **The GNOME Project**. References to GNOME Files (Nautilus) are solely for factual interoperability and benchmark comparison.
