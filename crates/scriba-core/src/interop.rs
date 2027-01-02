use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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

/// Operation kind requested via `org.freedesktop.impl.portal.FileChooser`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileChooserKind {
    OpenFile,
    SaveFile,
    SaveFiles,
}

/// Single filter rule inside a Freedesktop FileChooser filter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileFilterRule {
    Glob(String),
    Mime(String),
}

/// Named file filter sent by `org.freedesktop.impl.portal.FileChooser`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChooserFilter {
    pub name: String,
    pub rules: Vec<FileFilterRule>,
}

impl FileChooserFilter {
    /// Returns `true` when `rules` is empty or any rule matches the entry's filename/MIME type.
    pub fn matches_entry(&self, name: &str, mime: Option<&str>) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        self.rules.iter().any(|rule| match rule {
            FileFilterRule::Glob(pat) => glob_matches(pat, name),
            FileFilterRule::Mime(pat) => mime.is_some_and(|m| mime_matches(pat, m)),
        })
    }
}

fn mime_matches(pattern: &str, candidate: &str) -> bool {
    let pat = pattern.trim().to_ascii_lowercase();
    let cand = candidate.trim().to_ascii_lowercase();
    if pat == "*/*" || pat == cand {
        return true;
    }
    if let Some(prefix) = pat.strip_suffix("/*") {
        return cand
            .split_once('/')
            .is_some_and(|(kind, _)| kind == prefix);
    }
    false
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

fn glob_match_slice(pat: &[char], text: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < text.len() {
        if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if pi < pat.len() && pat[pi] == '?' {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '[' {
            if let Some((matched, next_pi)) = match_char_class(&pat[pi..], text[ti]) {
                if matched {
                    pi += next_pi;
                    ti += 1;
                } else if let Some(sp) = star_pi {
                    pi = sp + 1;
                    star_ti += 1;
                    ti = star_ti;
                } else {
                    return false;
                }
            } else if pat[pi] == text[ti] {
                pi += 1;
                ti += 1;
            } else if let Some(sp) = star_pi {
                pi = sp + 1;
                star_ti += 1;
                ti = star_ti;
            } else {
                return false;
            }
        } else if pi < pat.len() && pat[pi] == text[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn match_char_class(pat: &[char], ch: char) -> Option<(bool, usize)> {
    let mut i = 1usize;
    if i >= pat.len() {
        return None;
    }
    let negated = pat[i] == '!' || pat[i] == '^';
    if negated {
        i += 1;
    }
    let start = i;
    let mut matched = false;
    while i < pat.len() {
        if pat[i] == ']' && i > start {
            return Some((if negated { !matched } else { matched }, i + 1));
        }
        if i + 2 < pat.len() && pat[i + 1] == '-' && pat[i + 2] != ']' {
            if ch >= pat[i] && ch <= pat[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if ch == pat[i] {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

/// Optional extra combobox or boolean checkbox shown in the FileChooser footer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChooserChoice {
    pub id: String,
    pub label: String,
    /// Empty list indicates a boolean toggle (`"true"` / `"false"`).
    pub options: Vec<(String, String)>,
    pub initial: String,
}

/// IPC payload sent from the headless FileChooser portal daemon to the GPUI picker dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChooserRequest {
    pub kind: FileChooserKind,
    pub title: String,
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub directory: bool,
    pub current_folder: Option<PathBuf>,
    pub current_name: Option<String>,
    pub current_file: Option<PathBuf>,
    pub save_files: Vec<String>,
    pub filters: Vec<FileChooserFilter>,
    pub current_filter: Option<FileChooserFilter>,
    pub choices: Vec<FileChooserChoice>,
}

/// IPC payload returned from the GPUI picker dialog to the headless FileChooser portal daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChooserResponse {
    pub cancelled: bool,
    pub uris: Vec<String>,
    pub choices: Vec<(String, String)>,
    pub current_filter: Option<FileChooserFilter>,
}

impl FileChooserResponse {
    pub fn cancelled() -> Self {
        Self {
            cancelled: true,
            uris: Vec::new(),
            choices: Vec::new(),
            current_filter: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_chooser_filter_matches_globs_classes_and_mimes() {
        let images = FileChooserFilter {
            name: "Images".into(),
            rules: vec![
                FileFilterRule::Glob("*.[iI][cC][oO]".into()),
                FileFilterRule::Glob("photo?.jpg".into()),
                FileFilterRule::Mime("image/png".into()),
                FileFilterRule::Mime("image/*".into()),
            ],
        };
        assert!(images.matches_entry("favicon.ICO", None));
        assert!(images.matches_entry("app.ico", None));
        assert!(images.matches_entry("photo1.jpg", None));
        assert!(!images.matches_entry("photo10.jpg", None));
        assert!(images.matches_entry("unnamed", Some("image/webp")));
        assert!(!images.matches_entry("notes.txt", Some("text/plain")));

        let empty = FileChooserFilter {
            name: "All".into(),
            rules: Vec::new(),
        };
        assert!(empty.matches_entry("anything.bin", None));
    }
}
