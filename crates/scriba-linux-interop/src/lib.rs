//! Ubuntu / GNOME desktop integration layer for Scriba.

pub mod clipboard;
pub mod dbus_service;
pub mod portal;
pub mod thumbnails;
pub mod volumes;
pub mod wayland_activation;
pub mod xdg;

use std::path::PathBuf;

use gio::prelude::FileExt;
use scriba_core::{
    Bookmark, BoxFuture, DesktopApp, DesktopInterop, FileClipboardPayload, InteropError,
    ScribaUri, ThumbnailSize, UserDirs,
};

pub use clipboard::LinuxClipboard;
pub use dbus_service::{start_file_manager1_service, try_forward_to_running_instance};
pub use portal::{run_file_chooser_portal_daemon, watch_portal_appearance};
pub use thumbnails::ThumbnailService;
pub use volumes::LinuxVolumeManager;
pub use wayland_activation::activate_wayland_surface_with_token;
pub use xdg::trash::TrashVfsProvider;

/// Real Linux/GNOME implementation of [`DesktopInterop`].
#[derive(Clone)]
pub struct LinuxDesktopInterop {
    user_dirs: UserDirs,
    clipboard: LinuxClipboard,
    thumbnails: ThumbnailService,
    icons: xdg::icons::SystemIconResolver,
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
            icons: xdg::icons::SystemIconResolver::new(),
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

    fn resolve_file_icon_path(&self, filename: &str, mime_hint: Option<&str>) -> Option<PathBuf> {
        self.icons.resolve(filename, mime_hint)
    }

    fn resolve_fuse_path(&self, uri: &ScribaUri) -> Option<PathBuf> {
        if let Some(local) = uri.to_local_path() {
            return Some(local);
        }
        gio::File::for_uri(uri.as_str()).path()
    }

    fn open_in_terminal(&self, dir_uri: &ScribaUri) -> BoxFuture<'_, Result<(), InteropError>> {
        let uri = dir_uri.clone();
        Box::pin(async move { smol::unblock(move || xdg::mime_apps::open_in_terminal(&uri)).await })
    }
}
