use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};

use gio::prelude::*;

const MIMETYPE_SUBDIRS: &[&str] = &[
    "scalable/mimetypes",
    "256x256/mimetypes",
    "128x128/mimetypes",
    "64x64/mimetypes",
    "48x48/mimetypes",
];

const COMPOUND_EXTS: &[&str] = &[".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.lz"];

/// Resolves full-color Freedesktop MIME icons (`.svg` / `.png`) from the active
/// GNOME icon theme (`Adwaita`, `Yaru`, `hicolor`) with an in-memory O(1) cache.
///
/// Mirrors Nautilus's exact icon lookup while skipping monochrome `*-symbolic.svg`
/// assets so archives, HTML, Markdown, SRT, PDF, CSV, and code files render in full color.
#[derive(Clone)]
pub struct SystemIconResolver {
    themes: Arc<Vec<HashMap<String, PathBuf>>>,
    cache: Arc<RwLock<HashMap<String, Option<PathBuf>>>>,
}

impl Default for SystemIconResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemIconResolver {
    pub fn new() -> Self {
        let active = detect_active_icon_theme().unwrap_or_else(|| "Adwaita".into());
        let mut order = vec![active.clone()];
        for fallback in ["Adwaita", "Yaru", "hicolor"] {
            if !order.iter().any(|t| t == fallback) {
                order.push(fallback.into());
            }
        }

        let themes: Vec<HashMap<String, PathBuf>> = order
            .into_iter()
            .filter_map(|name| {
                let map = scan_theme_mimetypes(&name);
                if map.is_empty() { None } else { Some(map) }
            })
            .collect();

        Self {
            themes: Arc::new(themes),
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Resolves the best full-color icon file path for `filename` and optional `mime_hint`.
    pub fn resolve(&self, filename: &str, mime_hint: Option<&str>) -> Option<PathBuf> {
        let key = cache_key(filename, mime_hint);
        if let Ok(guard) = self.cache.read()
            && let Some(cached) = guard.get(&key)
        {
            return cached.clone();
        }

        let resolved = self.resolve_uncached(filename, mime_hint);
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, resolved.clone());
        }
        resolved
    }

    fn resolve_uncached(&self, filename: &str, mime_hint: Option<&str>) -> Option<PathBuf> {
        let ctype = if let Some(mime) = mime_hint {
            gio::content_type_from_mime_type(mime)
                .map(|g| g.to_string())
                .unwrap_or_else(|| mime.to_string())
        } else {
            let (guessed, _) = gio::content_type_guess(Some(filename), None);
            guessed.to_string()
        };

        let mut candidates: Vec<String> = Vec::with_capacity(12);
        let lower_name = filename.to_ascii_lowercase();

        // Preferred overrides for well-known formats so every icon in the
        // Nautilus reference look matches 1:1 across Adwaita + Yaru.
        for extra in extension_priority_icons(&lower_name) {
            push_unique(&mut candidates, extra);
        }

        // Exact GIO themed icon fallback chain used by Nautilus.
        let icon = gio::content_type_get_icon(&ctype);
        if let Ok(themed) = icon.downcast::<gio::ThemedIcon>() {
            for name in themed.names() {
                let s = name.as_str();
                if !s.ends_with("-symbolic") {
                    push_unique(&mut candidates, s);
                }
            }
        }

        // Category fallbacks.
        for extra in extension_fallback_icons(&lower_name) {
            push_unique(&mut candidates, extra);
        }
        push_unique(&mut candidates, "application-x-generic");
        push_unique(&mut candidates, "text-x-generic");

        // Search primary theme across ALL candidates first so the active theme
        // (e.g. Adwaita's kraft zipper `package-x-generic.svg`, blue globe `text-html.svg`,
        // green card `x-office-document.svg`) stays visually consistent; then check
        // secondary themes (`Yaru`, `hicolor`) for formats the primary theme lacks
        // (e.g. `application-pdf.png`).
        for theme_map in self.themes.iter() {
            for name in &candidates {
                if let Some(path) = theme_map.get(name) {
                    return Some(path.clone());
                }
            }
        }

        None
    }
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_string());
    }
}

fn detect_active_icon_theme() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let trimmed = raw.trim().trim_matches('\'').trim_matches('"');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn scan_theme_mimetypes(theme_name: &str) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let root = Path::new("/usr/share/icons").join(theme_name);
    if !root.is_dir() {
        return map;
    }

    for subdir in MIMETYPE_SUBDIRS {
        let dir = root.join(subdir);
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !matches!(ext, "svg" | "png") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if stem.ends_with("-symbolic") {
                continue;
            }
            // First directory wins (scalable SVG > 256px PNG > 128px > 64px > 48px).
            map.entry(stem.to_string()).or_insert(path);
        }
    }

    map
}

fn cache_key(filename: &str, mime_hint: Option<&str>) -> String {
    if let Some(m) = mime_hint {
        return format!("mime:{m}");
    }
    let lower = filename.to_ascii_lowercase();
    for compound in COMPOUND_EXTS {
        if lower.ends_with(compound) {
            return format!("ext:{compound}");
        }
    }
    if let Some((_, ext)) = lower.rsplit_once('.')
        && !ext.is_empty()
        && !lower.starts_with('.')
    {
        return format!("ext:{ext}");
    }
    format!("name:{lower}")
}

fn extension_priority_icons(lower: &str) -> &'static [&'static str] {
    if lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".tar.bz2")
        || lower.ends_with(".tar.zst")
        || lower.ends_with(".zip")
        || lower.ends_with(".7z")
        || lower.ends_with(".rar")
        || lower.ends_with(".deb")
        || lower.ends_with(".rpm")
        || lower.ends_with(".apk")
        || lower.ends_with(".jar")
        || lower.ends_with(".gz")
        || lower.ends_with(".xz")
        || lower.ends_with(".bz2")
        || lower.ends_with(".zst")
    {
        &["package-x-generic"]
    } else if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml") {
        &["text-html"]
    } else if lower.ends_with(".md")
        || lower.ends_with(".markdown")
        || lower.ends_with(".rst")
        || lower.ends_with(".odt")
        || lower.ends_with(".doc")
        || lower.ends_with(".docx")
        || lower.ends_with(".rtf")
    {
        &["x-office-document"]
    } else if lower.ends_with(".xls") || lower.ends_with(".xlsx") || lower.ends_with(".ods") {
        &["x-office-spreadsheet"]
    } else if lower.ends_with(".ppt") || lower.ends_with(".pptx") || lower.ends_with(".odp") {
        &["x-office-presentation"]
    } else if lower.ends_with(".txt")
        || lower.ends_with(".srt")
        || lower.ends_with(".vtt")
        || lower.ends_with(".sub")
        || lower.ends_with(".csv")
        || lower.ends_with(".log")
        || lower.ends_with(".step")
        || lower.ends_with(".stp")
        || lower.ends_with(".ini")
        || lower.ends_with(".cfg")
        || lower.ends_with(".conf")
    {
        &["text-x-generic"]
    } else if lower.ends_with(".pdf") {
        &["application-pdf"]
    } else if lower.ends_with(".sh")
        || lower.ends_with(".bash")
        || lower.ends_with(".zsh")
        || lower.ends_with(".py")
        || lower.ends_with(".rs")
        || lower.ends_with(".js")
        || lower.ends_with(".ts")
        || lower.ends_with(".tsx")
        || lower.ends_with(".jsx")
        || lower.ends_with(".c")
        || lower.ends_with(".cpp")
        || lower.ends_with(".h")
        || lower.ends_with(".hpp")
        || lower.ends_with(".go")
        || lower.ends_with(".java")
        || lower.ends_with(".json")
        || lower.ends_with(".toml")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
        || lower.ends_with(".xml")
        || lower.ends_with(".css")
        || lower.ends_with(".sql")
    {
        &["text-x-script"]
    } else {
        &[]
    }
}

fn extension_fallback_icons(lower: &str) -> &'static [&'static str] {
    if lower.ends_with(".pdf") {
        &["application-pdf", "x-office-document"]
    } else if lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
        || lower.ends_with(".svg")
        || lower.ends_with(".avif")
        || lower.ends_with(".heif")
        || lower.ends_with(".jxl")
        || lower.ends_with(".bmp")
        || lower.ends_with(".tiff")
    {
        &["image-x-generic"]
    } else if lower.ends_with(".mp4")
        || lower.ends_with(".mkv")
        || lower.ends_with(".webm")
        || lower.ends_with(".avi")
        || lower.ends_with(".mov")
    {
        &["video-x-generic"]
    } else if lower.ends_with(".mp3")
        || lower.ends_with(".flac")
        || lower.ends_with(".ogg")
        || lower.ends_with(".wav")
        || lower.ends_with(".m4a")
        || lower.ends_with(".opus")
    {
        &["audio-x-generic"]
    } else if lower.ends_with(".ttf")
        || lower.ends_with(".otf")
        || lower.ends_with(".woff")
        || lower.ends_with(".woff2")
    {
        &["font-x-generic"]
    } else {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nautilus_icons_for_common_formats() {
        let resolver = SystemIconResolver::new();
        for name in [
            "delta-linux-x86_64.tar.gz",
            "SwarmHubTest.zip",
            "anydesk.deb",
            "ramnicu-sarat-1943.html",
            "HANDOFF.md",
            "movie.RO.srt",
            "notes.txt",
            "report.csv",
            "shooter_v3.step",
            "main.rs",
            "document.pdf",
        ] {
            let icon = resolver.resolve(name, None);
            assert!(icon.is_some(), "expected system icon for {name}");
            let path = icon.unwrap();
            assert!(path.is_file(), "icon file does not exist: {}", path.display());
            assert!(
                !path.to_string_lossy().contains("-symbolic"),
                "expected full-color icon, got symbolic: {}",
                path.display()
            );
        }

        // Verify archives get package-x-generic and html gets text-html.
        assert!(
            resolver
                .resolve("archive.tar.gz", None)
                .unwrap()
                .to_string_lossy()
                .contains("package-x-generic")
        );
        assert!(
            resolver
                .resolve("index.html", None)
                .unwrap()
                .to_string_lossy()
                .contains("text-html")
        );
    }
}
