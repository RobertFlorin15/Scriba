//! Ubuntu / GNOME desktop integration layer for Scriba.

pub mod clipboard;
pub mod thumbnails;
pub mod xdg;

use std::path::PathBuf;

use scriba_core::{
    Bookmark, BoxFuture, DesktopApp, DesktopInterop, FileClipboardPayload, InteropError,
    ScribaUri, ThumbnailSize, UserDirs, VolumeEvent, VolumeInfo, VolumeManager,
};

pub use clipboard::LinuxClipboard;
pub use thumbnails::ThumbnailService;
pub use xdg::trash::TrashVfsProvider;

/// Real Linux/GNOME implementation of [`DesktopInterop`].
#[derive(Clone)]
pub struct LinuxDesktopInterop {
    user_dirs: UserDirs,
    clipboard: LinuxClipboard,
    thumbnails: ThumbnailService,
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
            clipboard: LinuxClipboard::new(),
            thumbnails: ThumbnailService::new(),
        }
    }
}

impl DesktopInterop for LinuxDesktopInterop {
    fn trash_files(&self, uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
        let uris = uris.to_vec();
        Box::pin(async move { smol::unblock(move || xdg::trash::trash_files(&uris)).await })
    }

    fn restore_trashed(&self, trash_uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
        let uris = trash_uris.to_vec();
        Box::pin(async move { smol::unblock(move || xdg::trash::restore_trashed(&uris)).await })
    }

    fn empty_trash(&self) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async move { smol::unblock(xdg::trash::empty_trash).await })
    }

    fn detect_mime(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<String, InteropError>> {
        let uri = uri.clone();
        Box::pin(async move { smol::unblock(move || xdg::mime_apps::detect_mime(&uri)).await })
    }

    fn apps_for_mime(&self, mime: &str) -> BoxFuture<'_, Result<Vec<DesktopApp>, InteropError>> {
        let mime = mime.to_string();
        Box::pin(async move { smol::unblock(move || xdg::mime_apps::apps_for_mime(&mime)).await })
    }

    fn open_default(
        &self,
        uris: &[ScribaUri],
        activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        let uris = uris.to_vec();
        Box::pin(async move {
            smol::unblock(move || xdg::mime_apps::open_default(&uris, activation_token)).await
        })
    }

    fn open_with(
        &self,
        app_id: &str,
        uris: &[ScribaUri],
        activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        let app_id = app_id.to_string();
        let uris = uris.to_vec();
        Box::pin(async move {
            smol::unblock(move || xdg::mime_apps::open_with(&app_id, &uris, activation_token)).await
        })
    }

    fn set_default_app(&self, mime: &str, app_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        let mime = mime.to_string();
        let app_id = app_id.to_string();
        Box::pin(async move {
            smol::unblock(move || xdg::mime_apps::set_default_app(&mime, &app_id)).await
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
        payload: &FileClipboardPayload,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        let clipboard = self.clipboard.clone();
        let payload = payload.clone();
        Box::pin(async move { smol::unblock(move || clipboard.write(&payload)).await })
    }

    fn read_file_clipboard(
        &self,
    ) -> BoxFuture<'_, Result<Option<FileClipboardPayload>, InteropError>> {
        let clipboard = self.clipboard.clone();
        Box::pin(async move { smol::unblock(move || clipboard.read()).await })
    }

    fn request_thumbnail(
        &self,
        uri: &ScribaUri,
        mtime: u64,
        size: ThumbnailSize,
        epoch: u64,
    ) -> BoxFuture<'_, Result<Option<PathBuf>, InteropError>> {
        let thumbnails = self.thumbnails.clone();
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || thumbnails.fetch_or_generate(&uri, mtime, size, epoch)).await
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
