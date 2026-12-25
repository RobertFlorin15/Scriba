use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use image::imageops::FilterType;
use scriba_core::{InteropError, ScribaUri, ThumbnailSize};

use crate::thumbnails::cache::{
    is_valid_cached_thumbnail, thumbnail_cache_path, thumbnails_cache_root, write_png_with_metadata,
};
use crate::xdg::mime_apps::detect_mime;

/// Asynchronous Freedesktop thumbnail service with viewport-epoch cancellation.
#[derive(Clone)]
pub struct ThumbnailService {
    cache_root: PathBuf,
    latest_epoch: Arc<AtomicU64>,
    thumbnailers: Arc<HashMap<String, String>>,
    has_bwrap: bool,
}

impl Default for ThumbnailService {
    fn default() -> Self {
        Self::new()
    }
}

impl ThumbnailService {
    pub fn new() -> Self {
        Self {
            cache_root: thumbnails_cache_root(),
            latest_epoch: Arc::new(AtomicU64::new(0)),
            thumbnailers: Arc::new(load_system_thumbnailers()),
            has_bwrap: Path::new("/usr/bin/bwrap").exists(),
        }
    }

    pub fn with_cache_root(cache_root: PathBuf) -> Self {
        Self {
            cache_root,
            latest_epoch: Arc::new(AtomicU64::new(0)),
            thumbnailers: Arc::new(HashMap::new()),
            has_bwrap: false,
        }
    }

    /// Generates or fetches a cached thumbnail, skipping stale viewport epochs.
    pub fn fetch_or_generate(
        &self,
        uri: &ScribaUri,
        mtime: u64,
        size: ThumbnailSize,
        epoch: u64,
    ) -> Result<Option<PathBuf>, InteropError> {
        // Advance latest epoch monotonically and reject obsolete requests.
        let prev = self.latest_epoch.fetch_max(epoch, Ordering::AcqRel);
        if epoch < prev {
            return Ok(None);
        }

        let cache_path = thumbnail_cache_path(&self.cache_root, uri, size);
        if is_valid_cached_thumbnail(&cache_path, uri, mtime) {
            return Ok(Some(cache_path));
        }

        // Reuse existing Nautilus thumbnails across both `large` and `normal` caches
        // before spawning any decoder or external thumbnailer.
        let alt_size = match size {
            ThumbnailSize::Normal => ThumbnailSize::Large,
            ThumbnailSize::Large => ThumbnailSize::Normal,
        };
        let alt_path = thumbnail_cache_path(&self.cache_root, uri, alt_size);
        if is_valid_cached_thumbnail(&alt_path, uri, mtime) {
            return Ok(Some(alt_path));
        }

        let Some(local_path) = uri.to_local_path() else {
            return Ok(None);
        };
        if !local_path.is_file() {
            return Ok(None);
        }

        let max_dim = match size {
            ThumbnailSize::Normal => 128,
            ThumbnailSize::Large => 256,
        };

        if is_builtin_image(&local_path) {
            let img = image::open(&local_path)
                .map_err(|e| InteropError::Other(format!("decode image failed: {e}")))?;
            let thumb = img.resize(max_dim, max_dim, FilterType::Triangle).to_rgba8();
            write_png_with_metadata(&cache_path, &thumb, uri, mtime)?;
            return Ok(Some(cache_path));
        }

        // Check if epoch became stale before running external thumbnailer.
        if epoch < self.latest_epoch.load(Ordering::Acquire) {
            return Ok(None);
        }

        // Only invoke external thumbnailers for visual/document media so archives,
        // HTML, Markdown, SRT, CSV, and text keep their crisp Nautilus MIME icons.
        if !is_external_thumbnail_candidate(&local_path) {
            return Ok(None);
        }

        let mime = detect_mime(uri).unwrap_or_default();
        if let Some(exec_tpl) = self.thumbnailers.get(&mime)
            && self.run_external_thumbnailer(exec_tpl, uri, &local_path, &cache_path, max_dim, mtime)
        {
            return Ok(Some(cache_path));
        }

        Ok(None)
    }

    fn run_external_thumbnailer(
        &self,
        exec_tpl: &str,
        uri: &ScribaUri,
        local_path: &Path,
        cache_path: &Path,
        max_dim: u32,
        mtime: u64,
    ) -> bool {
        let tmp_out = cache_path.with_extension(format!("ext-{}.png", std::process::id()));
        if let Some(parent) = cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let tokens: Vec<String> = exec_tpl
            .split_whitespace()
            .map(|tok| {
                tok.replace("%u", uri.as_str())
                    .replace("%i", &local_path.to_string_lossy())
                    .replace("%o", &tmp_out.to_string_lossy())
                    .replace("%s", &max_dim.to_string())
            })
            .collect();
        let Some((program, args)) = tokens.split_first() else {
            return false;
        };

        let status = if self.has_bwrap {
            let mut cmd = Command::new("/usr/bin/bwrap");
            cmd.args(["--unshare-net", "--ro-bind", "/", "/"])
                .arg("--bind")
                .arg(cache_path.parent().unwrap_or_else(|| Path::new("/tmp")))
                .arg(cache_path.parent().unwrap_or_else(|| Path::new("/tmp")))
                .args(["--dev", "/dev", "--proc", "/proc", "--die-with-parent", program])
                .args(args);
            cmd.status()
        } else {
            Command::new(program).args(args).status()
        };

        let ok = status.is_ok_and(|s| s.success()) && tmp_out.is_file();
        if ok && let Ok(img) = image::open(&tmp_out) {
            let rgba = img.to_rgba8();
            let written = write_png_with_metadata(cache_path, &rgba, uri, mtime).is_ok();
            let _ = fs::remove_file(&tmp_out);
            return written;
        }
        let _ = fs::remove_file(&tmp_out);
        false
    }
}

fn is_builtin_image(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff"
    )
}

fn is_external_thumbnail_candidate(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf"
            | "svg"
            | "avif"
            | "heif"
            | "heic"
            | "jxl"
            | "mp4"
            | "mkv"
            | "webm"
            | "avi"
            | "mov"
            | "m4v"
            | "ttf"
            | "otf"
            | "woff"
            | "exr"
            | "qoi"
    )
}

fn load_system_thumbnailers() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let dir = Path::new("/usr/share/thumbnailers");
    let Ok(rd) = fs::read_dir(dir) else {
        return map;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("thumbnailer") {
            continue;
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            continue;
        };
        let mut exec = None;
        let mut mimes = Vec::new();
        for line in contents.lines() {
            let trimmed = line.trim();
            if let Some(v) = trimmed.strip_prefix("Exec=") {
                exec = Some(v.to_string());
            } else if let Some(v) = trimmed.strip_prefix("MimeType=") {
                mimes.extend(v.split(';').filter(|s| !s.is_empty()).map(ToOwned::to_owned));
            }
        }
        if let Some(exec_cmd) = exec {
            for mime in mimes {
                map.entry(mime).or_insert_with(|| exec_cmd.clone());
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn generates_and_validates_shared_freedesktop_thumbnail() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src_png = tmp.path().join("sample.png");
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_fn(256, 128, |x, y| Rgba([x as u8, y as u8, 200, 255]));
        img.save(&src_png).unwrap();

        let uri = ScribaUri::from_local_path(&src_png);
        let svc = ThumbnailService::with_cache_root(tmp.path().join("cache"));
        let thumb_path = svc
            .fetch_or_generate(&uri, 1_700_000_000, ThumbnailSize::Normal, 1)
            .unwrap()
            .expect("expected generated thumbnail");
        assert!(thumb_path.is_file());
        assert!(is_valid_cached_thumbnail(&thumb_path, &uri, 1_700_000_000));
        assert!(!is_valid_cached_thumbnail(&thumb_path, &uri, 1_700_000_001));

        // Stale epoch is dropped immediately.
        let skipped = svc
            .fetch_or_generate(&uri, 1_700_000_000, ThumbnailSize::Large, 0)
            .unwrap();
        assert!(skipped.is_none());
    }
}
