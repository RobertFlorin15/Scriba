use std::path::PathBuf;

use crate::{Bookmark, BoxFuture, InteropError, ScribaUri, UserDirs};

/// Clipboard transfer semantics matching `x-special/gnome-copied-files`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardAction {
    Copy,
    Cut,
}

/// File clipboard payload encoded as both `text/uri-list` and `x-special/gnome-copied-files`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileClipboardPayload {
    pub action: ClipboardAction,
    pub uris: Vec<ScribaUri>,
}

/// Installed `.desktop` application descriptor returned by MIME queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub icon_name: Option<String>,
    pub is_default: bool,
}

/// Freedesktop Thumbnail Managing Standard cache sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbnailSize {
    /// 128×128 px (`~/.cache/thumbnails/normal`)
    Normal,
    /// 256×256 px (`~/.cache/thumbnails/large`)
    Large,
}

/// Commands received from external apps via `org.freedesktop.FileManager1`
/// or forwarded by a secondary Scriba instance via `io.github.scriba.Application`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileManagerCommand {
    OpenLocations {
        uris: Vec<ScribaUri>,
        startup_id: String,
        new_window: bool,
    },
    ShowFolders {
        uris: Vec<ScribaUri>,
        startup_id: String,
    },
    ShowItems {
        uris: Vec<ScribaUri>,
        startup_id: String,
    },
    ShowItemProperties {
        uris: Vec<ScribaUri>,
        startup_id: String,
    },
}

/// Color scheme preference reported by `org.freedesktop.portal.Settings`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortalThemePreference {
    #[default]
    Default,
    PreferDark,
    PreferLight,
}

/// sRGB color reported by the desktop portal (`0..=255` per channel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Converts Freedesktop portal normalized `[0.0, 1.0]` RGB channels to `RgbColor`.
    /// Values outside `[0.0, 1.0]` indicate "unset" per the XDG Desktop Portal spec.
    pub fn from_unit_f64(r: f64, g: f64, b: f64) -> Option<Self> {
        if !(0.0..=1.0).contains(&r)
            || !(0.0..=1.0).contains(&g)
            || !(0.0..=1.0).contains(&b)
        {
            return None;
        }
        Some(Self {
            r: (r * 255.0).round() as u8,
            g: (g * 255.0).round() as u8,
            b: (b * 255.0).round() as u8,
        })
    }

    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

/// Desktop appearance state reported by `org.freedesktop.portal.Settings`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortalAppearance {
    pub color_scheme: PortalThemePreference,
    pub accent_color: Option<RgbColor>,
}

/// Unified desktop integration facade consumed by `scriba-ui`.
pub trait DesktopInterop: Send + Sync {
    // XDG Trash
    fn trash_files(&self, uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>>;
    fn restore_trashed(&self, trash_uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>>;
    fn empty_trash(&self) -> BoxFuture<'_, Result<(), InteropError>>;

    // MIME & Applications
    fn detect_mime(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<String, InteropError>>;
    fn apps_for_mime(&self, mime: &str) -> BoxFuture<'_, Result<Vec<DesktopApp>, InteropError>>;
    fn open_default(
        &self,
        uris: &[ScribaUri],
        activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>>;
    fn open_with(
        &self,
        app_id: &str,
        uris: &[ScribaUri],
        activation_token: Option<String>,
    ) -> BoxFuture<'_, Result<(), InteropError>>;
    fn set_default_app(&self, mime: &str, app_id: &str) -> BoxFuture<'_, Result<(), InteropError>>;

    // XDG User Dirs & GTK Bookmarks Sync
    fn user_dirs(&self) -> UserDirs;
    fn read_bookmarks(&self) -> Result<Vec<Bookmark>, InteropError>;
    fn save_bookmarks(&self, bookmarks: &[Bookmark]) -> Result<(), InteropError>;
    fn watch_bookmarks(&self) -> async_channel::Receiver<Vec<Bookmark>>;

    // Clipboard (`text/uri-list` + `x-special/gnome-copied-files`)
    fn write_file_clipboard(
        &self,
        payload: &FileClipboardPayload,
    ) -> BoxFuture<'_, Result<(), InteropError>>;
    fn read_file_clipboard(&self)
    -> BoxFuture<'_, Result<Option<FileClipboardPayload>, InteropError>>;

    // Shared Freedesktop Thumbnails
    fn request_thumbnail(
        &self,
        uri: &ScribaUri,
        mtime: u64,
        size: ThumbnailSize,
        epoch: u64,
    ) -> BoxFuture<'_, Result<Option<PathBuf>, InteropError>>;

    /// Resolves a full-color Freedesktop MIME icon path (`.svg` / `.png`) from
    /// the active system icon theme (Adwaita / Yaru / hicolor), matching Nautilus.
    fn resolve_file_icon_path(&self, filename: &str, mime_hint: Option<&str>) -> Option<PathBuf>;

    /// Resolves a local or GVFS FUSE filesystem path (e.g. `/run/user/$UID/gvfs/...`)
    /// without blocking network I/O, used for external drag-and-drop and portal URIs.
    fn resolve_fuse_path(&self, uri: &ScribaUri) -> Option<PathBuf> {
        uri.to_local_path()
    }

    /// Opens a terminal emulator rooted at `dir_uri` (or its parent directory if `dir_uri` is a file).
    fn open_in_terminal(&self, _dir_uri: &ScribaUri) -> BoxFuture<'_, Result<(), InteropError>> {
        Box::pin(async { Err(InteropError::Other("open_in_terminal not supported".into())) })
    }
}
