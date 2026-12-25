# Scriba — Architectural Specification

> **Scriba** (*Latin: scribe, clerk*) is a high-performance, GPU-accelerated Linux file manager built in **Rust** with **GPUI** (`0.3`), combining 120Hz+ virtualized rendering and keyboard-first power-user ergonomics with first-class **Ubuntu / GNOME (Wayland & X11)** desktop integration.

---

## 1. Design Decisions & Target Environment

| Component | Target / Decision | Rationale |
| :--- | :--- | :--- |
| **OS / Session** | Ubuntu 26.04.1 LTS (`resolute`), GNOME Mutter (Wayland default, X11 parity) | First-class Ubuntu daily-driver replacement for Nautilus |
| **Rust Toolchain** | `edition = "2024"`, `resolver = "3"` (`rust-toolchain.toml` pins `1.101.0`) | Matches `gpui 0.3` / `gpui-macros 0.3` requirement (`str::trim_prefix`) without changing global default |
| **UI Framework** | `gpui = "0.3"`, `gpui_platform = "0.3"` | GPU-accelerated 120Hz+ rendering, `uniform_list`, `BackgroundExecutor` |
| **Windowing Features** | **`wayland` default**, `x11` opt-in Cargo feature | Compiles cleanly out-of-the-box on Wayland; `x11` requires `libxkbcommon-x11-dev` |
| **Visual Aesthetic** | **Dense minimalist dark UI** | 26px compact rows, crisp 1px dividers, monospace metadata columns, subtle focus borders |
| **GLib / GVfs** | `gio = "0.22"`, `gio-unix = "0.22"`, `glib = "0.22"` (headless, zero GTK) | Full GVfs support (`smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`, `admin://`, `trash://`) without pulling in GTK widgets |
| **Async Stack** | `smol = "2.0"`, `async-channel = "2.5"`, `zbus = "6.8"` | Zero-Tokio runtime alignment across GPUI and `zbus` |

---

## 2. Cargo Workspace Structure & Strict Dependency Boundaries

Separation of concerns is enforced at compile time by the Cargo dependency graph. **`scriba-ui` depends only on `gpui` and `scriba-core`**—never on `gio`, `zbus`, `rustix`, `notify`, `scriba-vfs`, or `scriba-linux-interop`.

```text
Scriba/
├── Cargo.toml                         # Workspace root (edition = "2024", resolver = "3")
├── SPEC.md                            # Living architectural specification
├── assets/
│   ├── icons/                         # Embedded SVG icon set (future)
│   └── desktop/                       # .desktop & FileManager1 D-Bus .service (Phase 4)
└── crates/
    ├── scriba-core/                   # Pure domain types, ScribaUri, traits, errors
    │   └── src/
    │       ├── lib.rs
    │       ├── error.rs               # VfsError / InteropError (thiserror)
    │       ├── uri.rs                 # ScribaUri (RFC 3986 percent-encoded URIs)
    │       ├── node.rs                # VfsNode trait, VfsEntry, FileKind
    │       ├── vfs.rs                 # VfsProvider, DirStream, WatchStream, AuthPrompt
    │       ├── ops.rs                 # FileOperation, FileOperationQueue, OpProgress, ConflictRequest
    │       ├── volume.rs              # VolumeManager, VolumeInfo, VolumeEvent
    │       ├── interop.rs             # DesktopInterop, FileClipboardPayload, DesktopApp, ThumbnailSize
    │       └── query.rs               # SortSpec, FilterSpec, compute_visible_indices, Bookmark, UserDirs
    │
    ├── scriba-vfs/                    # Filesystem providers + Async Operations Queue
    │   └── src/
    │       ├── lib.rs
    │       ├── router.rs              # CompositeVfsRouter (local fast-path + fallback providers)
    │       ├── local/
    │       │   ├── mod.rs             # LocalFsProvider (batched streaming, Unix metadata, CRUD)
    │       │   └── watcher.rs         # notify (inotify) non-recursive watcher
    │       ├── gvfs/                  # Phase 3: dedicated glib::MainContext worker + MountOperation bridge
    │       └── ops_queue/             # Phase 2: OpQueueEngine (copy_file_range / FICLONE, pause/cancel/conflicts)
    │
    ├── scriba-linux-interop/          # Ubuntu / GNOME integration layer
    │   └── src/
    │       ├── lib.rs                 # LinuxDesktopInterop + StubVolumeManager
    │       ├── xdg/
    │       │   ├── user_dirs.rs       # ~/.config/user-dirs.dirs parser (Phase 1)
    │       │   ├── bookmarks.rs       # ~/.config/gtk-3.0/bookmarks read/write/watch (Phase 1)
    │       │   ├── trash.rs           # Phase 2: XDG Trash spec + .Trash-$UID
    │       │   └── mime_apps.rs       # Phase 2: gio::ContentType + gio::AppInfo
    │       ├── thumbnails/            # Phase 2: ~/.cache/thumbnails MD5 + image + /usr/share/thumbnailers
    │       ├── clipboard/             # Phase 2: text/uri-list + x-special/gnome-copied-files
    │       ├── volumes/               # Phase 3: org.freedesktop.UDisks2 + LUKS + gio::VolumeMonitor
    │       ├── dbus_service/          # Phase 3: org.freedesktop.FileManager1 + single-instance
    │       └── portal/                # Phase 4: org.freedesktop.portal.Settings
    │
    ├── scriba-ui/                     # Pure GPUI 0.3 minimalist dense frontend
    │   └── src/
    │       ├── lib.rs
    │       ├── theme.rs               # Dense minimalist dark/light palettes & sizing tokens
    │       ├── keymap.rs              # Context-aware actions + Vim & standard bindings
    │       ├── format.rs              # Byte size, timestamp, and Unix mode formatters
    │       ├── state/                 # DirModel, TabState, PaneState, InputMode
    │       └── views/                 # WorkspaceView, Sidebar, PaneView, StatusBar
    │
    └── scriba-app/                    # Thin binary crate (`scriba`): CLI, tracing, DI wiring
        └── src/main.rs
```

### Dependency DAG

```text
scriba-app ──▶ scriba-ui ───────────────┐
           ├──▶ scriba-vfs ─────────────┼──▶ scriba-core (pure traits & domain types)
           └──▶ scriba-linux-interop ───┘
```

### Key Crate Matrix

| Layer | Crates | Role |
| :--- | :--- | :--- |
| **UI & Rendering** | `gpui = "0.3"`, `gpui_platform = "0.3"` | GPU-accelerated 120Hz+ UI, `uniform_list`, `BackgroundExecutor`, Wayland/X11 |
| **Async / IPC** | `async-channel = "2.5"`, `futures = "0.3"`, `smol = "2.0"` | Non-blocking channels and executor alignment without Tokio |
| **Local FS Fast-Path** | `std::fs` / `rustix = "1.1"` (Phase 2), `notify = "9.0"` | Low-overhead syscalls (`statx`, `copy_file_range`, `ioctl_ficlone`), `inotify` watching |
| **GVfs & GNOME Core** | `gio = "0.22"`, `gio-unix = "0.22"`, `glib = "0.22"` (Phase 2/3) | Headless GVfs, MIME, `AppInfo`, `VolumeMonitor`, `FileMonitor` |
| **D-Bus & Volumes** | `zbus = "6.8"` (Phase 3/4) | `org.freedesktop.UDisks2`, `org.freedesktop.FileManager1`, `org.freedesktop.portal.Settings` |
| **Thumbnails & Media** | `image = "0.25"`, `md-5 = "0.10"`, `png = "0.17"` (Phase 2) | Shared Freedesktop thumbnail cache (`~/.cache/thumbnails`) |
| **Fuzzy Search & Config** | `nucleo-matcher = "0.3"`, `serde = "1"`, `toml = "0.8"` (Phase 4) | Instant fuzzy finder & hot-reloaded TOML configuration |
| **X11 Clipboard** | `x11rb = "0.13"` (Phase 2, optional `x11` feature) | Native X11 selection owner for `x-special/gnome-copied-files` + `text/uri-list` |

---

## 3. Four-Domain Thread & Concurrency Model

Nothing on the GPUI main thread ever blocks on disk I/O, D-Bus, GLib, or image decoding.

```text
┌──────────────────────────────────────────────────────────┐
│            GPUI Main Thread (120Hz+ / Vulkan)            │
│  WorkspaceView, DirModel, uniform_list, Keymap           │
│  cx.spawn() channel receivers ──▶ cx.notify()            │
└────────────▲───────────────────────────────▲─────────────┘
             │ batched chunks / progress     │ events / auth prompts
   ┌─────────┴──────────────┐      ┌─────────┴────────────────────────┐
   │ GPUI BackgroundExecutor│      │ Dedicated GLib Worker Thread     │
   │ & Worker Threads       │      │ (`scriba-glib-worker`, Phase 3)  │
   │ • LocalFsProvider I/O  │      │ • glib::MainContext + MainLoop   │
   │ • Sort/Filter/nucleo   │      │ • gio::File (smb/sftp/dav/mtp/   │
   │ • Thumbnail pool (P2)  │      │   google-drive/admin/trash)      │
   │ • OpQueueEngine (P2)   │      │ • gio::VolumeMonitor/FileMonitor │
   └────────────────────────┘      │ • gio::MountOperation bridge     │
                                   └──────────────────────────────────┘
   ┌──────────────────────────────────────────────────────────────────┐
   │ OS Event & D-Bus Tasks (smol + notify)                           │
   │ • notify: debounced inotify local directory & bookmarks watchers │
   │ • zbus: UDisks2, FileManager1, portal.Settings (Phase 3/4)       │
   └──────────────────────────────────────────────────────────────────┘
```

### Concurrency Guarantees

1. **Stale-Load Cancellation (`Task<T>` + Generation Counter):** Navigating increments `load_gen: u64` and replaces `PaneState::load_task`. Dropping the previous `DirStream` receiver immediately aborts local directory enumeration and (in Phase 3) triggers `gio::Cancellable::cancel()` on the GLib thread.
2. **Progressive Batched Enumeration (50k+ Files):** `VfsProvider::read_dir` returns a bounded `DirStream` flushing the first **256** entries immediately for sub-10ms Time-To-First-Paint and subsequent batches of **2,048** entries. `DirModel` stores `entries: Arc<Vec<VfsEntry>>` and computes `visible_indices: Vec<usize>` off the UI thread via `cx.background_executor().spawn(...)`.
3. **Safe `!Send` GLib/GIO Isolation (Phase 3):** All `gio` objects live strictly on `scriba-glib-worker`, driven by `glib::MainContext::spawn_local` consuming an `async_channel::Receiver<GioCommand>`. Interactive prompts (`admin://` Polkit, SMB/SFTP passwords) send an `AuthPrompt` with a `oneshot` reply channel to GPUI and await the response inside `spawn_local`, calling `mount_op.reply(...)` without blocking either thread.
4. **Viewport-Epoch Thumbnail Scheduling (Phase 2):** Thumbnail requests are tagged with a `viewport_epoch: u64`; stale requests from fast scrolling are discarded before decoding.

---

## 4. Core Rust Traits (`crates/scriba-core`)

- **`ScribaUri`:** RFC 3986 percent-encoded URI wrapper supporting `file://`, `smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`, `trash://`, and `admin://`, with local path conversion, parent/join helpers, and breadcrumb decomposition.
- **`VfsNode` & `VfsEntry`:** Unified read-only node interface and compact concrete entry stored inside `DirModel`.
- **`VfsProvider`:** Async streaming filesystem trait (`supports_scheme`, `read_dir`, `stat`, `create_dir`, `create_file`, `rename`, `delete_permanent`, `watch`, `read_preview`).
- **`FileOperation` & `FileOperationQueue`:** Queued, pausable, cancellable operations (`Copy`, `Move`, `Trash`, `RestoreFromTrash`, `EmptyTrash`, `DeletePermanent`, `ExtractArchive`) with interactive `ConflictRequest` resolution (`Overwrite`, `Skip`, `Rename`, `CancelAll`).
- **`VolumeManager`:** Real-time volume enumeration, mount, unmount, safe eject, and LUKS passphrase unlock.
- **`DesktopInterop`:** Facade for XDG Trash, MIME/AppInfo launching, User Dirs, GTK bookmarks sync, clipboard (`text/uri-list` + `x-special/gnome-copied-files`), and shared Freedesktop thumbnails.

---

## 5. GNOME Mutter Wayland Clipboard Architecture (Phase 2)

Two real-world constraints govern file clipboard interop on Ubuntu GNOME Wayland:
1. GNOME Mutter intentionally **does not implement** `ext-data-control-v1` or `zwlr_data_control_manager_v1`; clipboard offers must originate from a focused surface via `wl_data_device`.
2. Upstream `gpui` / `gpui_platform` `0.3` reads `text/uri-list` (`ClipboardEntry::ExternalPaths`), but does not natively emit `x-special/gnome-copied-files` (required by Nautilus to distinguish `copy` vs. `cut`).

**Solution:** Hide platform differences behind the clipboard methods of `DesktopInterop`:
- **X11 (`--features x11`):** Native `x11rb` selection owner thread serving `x-special/gnome-copied-files`, `text/uri-list`, and `UTF8_STRING`.
- **Wayland (Mutter):** Multi-MIME adapter (`wl-copy`/`wl-paste` transient surface acquiring a valid `wl_data_device` serial to serve both `x-special/gnome-copied-files` and `text/uri-list`), cleanly replaceable by an in-process `gpui_platform` multi-MIME patch later.

---

## 6. Phased Roadmap

### Phase 1 — MVP Local GPU File Browser *(Implemented)*
- 5-crate workspace + `SPEC.md` + core trait contracts in `scriba-core`.
- `LocalFsProvider` with batched streaming `read_dir`, Unix metadata, CRUD operations, and non-recursive `notify` (`inotify`) watching.
- Real `~/.config/user-dirs.dirs` & `~/.config/gtk-3.0/bookmarks` parsing, atomic save, and live watch.
- Dense minimalist dark GPUI 0.3 shell: collapsible sidebar, multi-tab bar, native Dual-Pane split view (`Ctrl+\` / `F3`), clickable breadcrumbs + `Ctrl+L` path input, `uniform_list` virtualized table with background sort/filter (`/`), Vim + standard navigation (`j`/`k`/`h`/`l`/`g`/`G`/`.`), inline New Folder (`Ctrl+Shift+N`) & Rename (`F2`).
- **Exit Criteria:** `cargo check`, `cargo test`, `cargo clippy` pass; synthetic 50,000-file directory streams & sorts smoothly; live `inotify` updates appear automatically.

### Phase 2 — XDG Compliance, Clipboard, Trash, Thumbnails & Operations Queue *(Implemented)*
- Full XDG Trash (`~/.local/share/Trash` + per-mount `.Trash-$UID`, `.trashinfo`, `trash://` view, Restore, Empty Trash).
- MIME detection & app launching (`gio::ContentType`, `gio::AppInfo`, Open / Open With / Set Default).
- Shared Freedesktop thumbnail cache (`~/.cache/thumbnails/{normal,large}`, MD5 URI hash, PNG `tEXt` validation, `image` + sandboxed `/usr/share/thumbnailers/`) and row-chunked virtualized Grid View.
- `OpQueueEngine` (`copy_file_range` / `FICLONE` reflink fast-path, pause/resume/cancel, Ops Drawer, Conflict Resolution Dialog).
- Cross-app clipboard (`text/uri-list` + `x-special/gnome-copied-files`) and external Drag-and-Drop.
- **Exit Criteria:** Copy/cut/paste seamlessly between Scriba and Nautilus; shared thumbnails reused without regeneration; pause/cancel/conflict flows verified on multi-GB copies.

### Phase 3 — GVfs, UDisks2 & Full GNOME Desktop Integration *(Implemented)*
- Dedicated `scriba-glib-worker` thread + `GvfsProvider` + `CompositeVfsRouter` (`smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`, `admin://` Polkit elevation) + `gio::FileMonitor`.
- Cross-thread `gio::MountOperation` -> GPUI `AuthDialog` bridge.
- Hybrid `zbus` (`org.freedesktop.UDisks2`) + `gio::VolumeMonitor` sidebar devices with mount/unmount/safe eject and LUKS passphrase unlock.
- `org.freedesktop.FileManager1` D-Bus service (`ShowFolders`, `ShowItems`, `ShowItemProperties`) + single-instance activation.
- **Exit Criteria:** Browse `sftp://`/`smb://`, open `admin:///etc`, unlock/eject a USB/LUKS volume, and trigger "Show in Folder" from Chrome/VS Code into Scriba.

### Phase 4 — Power-User Features, Polish & Hardening *(Implemented)*
- Instant Fuzzy Finder (`Ctrl+P` with `nucleo-matcher`), Command Palette (`Ctrl+Shift+P`), hot-reloaded `~/.config/scriba/{config,keymap}.toml`.
- Optional Quick-Preview Pane (`Space`/`F4`: images, text/code up to 64KB, rich metadata).
- Live theme/accent sync via `org.freedesktop.portal.Settings`.
- Archive extract/inspect in `OpQueueEngine`, 120Hz frame-time profiling, and `.desktop` / D-Bus `.service` packaging.
