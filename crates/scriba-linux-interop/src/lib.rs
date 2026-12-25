//! Ubuntu / GNOME desktop integration layer for Scriba.
//!
//! Phase 1 implements real XDG User Dirs (`~/.config/user-dirs.dirs`) and
//! bidirectional GTK bookmarks sync (`~/.config/gtk-3.0/bookmarks`) with live
//! `inotify` updates. Trash, MIME/AppInfo, shared thumbnails, clipboard interop,
//! UDisks2/LUKS, `org.freedesktop.FileManager1`, and portal theme sync are wired
//! cleanly behind [`DesktopInterop`] and [`VolumeManager`] for Phases 2–4.

pub mod xdg;

use std::path::PathBuf;

use scriba_core::{
    Bookmark, BoxFuture, DesktopApp, DesktopInterop, FileClipboardPayload, InteropError,
    ScribaUri, ThumbnailSize, UserDirs, VolumeEvent, VolumeInfo, VolumeManager,
};

/// Real Linux/GNOME implementation of [`DesktopInterop`].
#[derive(Clone)]
pub struct LinuxDesktopInterop {
    user_dirs: UserDirs,
}

impl Default for LinuxDesktopInterop {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxDesktopInterop {
    pub fn new() -> Self {
        Self {
            user_dirs: xdg::user_dirs::load_user_dirs(),
        }
    }
}

impl DesktopInterop for LinuxDesktopInterop {
    fn trash_files(&self, _uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async { Err(InteropError::Unsupported("XDG Trash lands in Phase 2".into())) })
    }

    fn restore_trashed(&self, _trash_uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async { Err(InteropError::Unsupported("XDG Trash lands in Phase 2".into())) })
    }

    fn empty_trash(&self) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async { Err(InteropError::Unsupported("XDG Trash lands in Phase 2".into())) })
    }

    fn detect_mime(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<String, InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "MIME detection via gio::ContentType lands in Phase 2".into(),
            ))
        })
    }

    fn apps_for_mime(&self, _mime: &str) -> BoxFuture<'_, Result<Vec<DesktopApp>, InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "AppInfo queries land in Phase 2".into(),
            ))
        })
    }

    fn open_default(
        &self,
        _uris: &[ScribaUri],
        _activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Default app launch lands in Phase 2".into(),
            ))
        })
    }

    fn open_with(
        &self,
        _app_id: &str,
        _uris: &[ScribaUri],
        _activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Open With app launch lands in Phase 2".into(),
            ))
        })
    }

    fn set_default_app(&self, _mime: &str, _app_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Default MIME handler update lands in Phase 2".into(),
            ))
        })
    }

    fn user_dirs(&self) -> UserDirs {
        self.user_dirs.clone()
    }

    fn read_bookmarks(&self) -> Result<Vec<Bookmark>, InteropError> {
        xdg::bookmarks::read_bookmarks()
    }

    fn save_bookmarks(&self, bookmarks: &[Bookmark]) -> Result<(), InteropError> {
        xdg::bookmarks::save_bookmarks(bookmarks)
    }

    fn watch_bookmarks(&self) -> async_channel::Receiver<Vec<Bookmark>> {
        xdg::bookmarks::watch_bookmarks()
    }

    fn write_file_clipboard(
        &self,
        _payload: &FileClipboardPayload,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Wayland/X11 file clipboard interop lands in Phase 2".into(),
            ))
        })
    }

    fn read_file_clipboard(
        &self,
    ) -> BoxFuture<'_, Result<Option<FileClipboardPayload>, InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Wayland/X11 file clipboard interop lands in Phase 2".into(),
            ))
        })
    }

    fn request_thumbnail(
        &self,
        _uri: &ScribaUri,
        _mtime: u64,
        _size: ThumbnailSize,
        _epoch: u64,
    ) -> BoxFuture<'_, Result<Option<PathBuf>, InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "Shared Freedesktop thumbnail cache lands in Phase 2".into(),
            ))
        })
    }
}

/// Phase 3 placeholder for the hybrid `UDisks2` + `gio::VolumeMonitor` manager.
#[derive(Clone, Default)]
pub struct StubVolumeManager;

impl StubVolumeManager {
    pub fn new() -> Self {
        Self
    }
}

impl VolumeManager for StubVolumeManager {
    fn list_volumes(&self) -> BoxFuture<'_, Result<Vec<VolumeInfo>, InteropError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn mount(&self, _volume_id: &str) -> BoxFuture<'_, Result<ScribaUri, InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "UDisks2/GVfs volume mounting lands in Phase 3".into(),
            ))
        })
    }

    fn unmount(&self, _volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "UDisks2/GVfs volume unmounting lands in Phase 3".into(),
            ))
        })
    }

    fn eject(&self, _volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "UDisks2/GVfs eject lands in Phase 3".into(),
            ))
        })
    }

    fn unlock_luks(
        &self,
        _volume_id: &str,
        _passphrase: &str,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async {
            Err(InteropError::Unsupported(
                "LUKS unlock via UDisks2 lands in Phase 3".into(),
            ))
        })
    }

    fn subscribe_events(&self) -> async_channel::Receiver<VolumeEvent> {
        let (_tx, rx) = async_channel::bounded(1);
        rx
    }
}
