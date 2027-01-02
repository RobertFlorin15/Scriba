use std::fs::{self, File};
use std::io::BufWriter;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::RgbaImage;
use md5::{Digest, Md5};
use scriba_core::{InteropError, ScribaUri, ThumbnailSize};

const FAIL_SUBDIR: &str = concat!("scriba-", env!("CARGO_PKG_VERSION"));
static NEXT_THUMB_TMP_ID: AtomicU64 = AtomicU64::new(1);

/// Returns the Freedesktop thumbnail cache root (`$XDG_CACHE_HOME/thumbnails` or `~/.cache/thumbnails`).
pub fn thumbnails_cache_root() -> PathBuf {
    let cache_home = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            home.join(".cache")
        });
    cache_home.join("thumbnails")
}

/// Computes the lowercase MD5 hex digest of the canonical URI string.
pub fn uri_md5_hex(uri: &ScribaUri) -> String {
    let digest = Md5::digest(uri.as_str().as_bytes());
    let mut out = String::with_capacity(32);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Computes the shared cache path for `uri` and `size` under `cache_root`.
pub fn thumbnail_cache_path(cache_root: &Path, uri: &ScribaUri, size: ThumbnailSize) -> PathBuf {
    let subdir = match size {
        ThumbnailSize::Normal => "normal",
        ThumbnailSize::Large => "large",
    };
    cache_root
        .join(subdir)
        .join(format!("{}.png", uri_md5_hex(uri)))
}

/// Computes the Freedesktop `fail/` marker path for `uri` under `cache_root`.
pub fn failed_thumbnail_path(cache_root: &Path, uri: &ScribaUri) -> PathBuf {
    cache_root
        .join("fail")
        .join(FAIL_SUBDIR)
        .join(format!("{}.png", uri_md5_hex(uri)))
}

/// Validates an existing cached PNG thumbnail against `Thumb::URI` and `Thumb::MTime`
/// across `tEXt`, `iTXt`, and `zTXt` chunks.
pub fn is_valid_cached_thumbnail(thumb_path: &Path, uri: &ScribaUri, expected_mtime: u64) -> bool {
    let Ok(file) = File::open(thumb_path) else {
        return false;
    };
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let Ok(reader) = decoder.read_info() else {
        return false;
    };
    let info = reader.info();
    let mut uri_ok = false;
    let mut mtime_ok = false;
    let expected_mtime_str = expected_mtime.to_string();
    let expected_uri = uri.as_str();

    let mut check_kv = |key: &str, text: &str| match key {
        "Thumb::URI" => uri_ok = text == expected_uri,
        "Thumb::MTime" => mtime_ok = text == expected_mtime_str,
        _ => {}
    };

    for chunk in &info.uncompressed_latin1_text {
        check_kv(&chunk.keyword, &chunk.text);
    }
    for chunk in &info.utf8_text {
        if let Ok(text) = chunk.get_text() {
            check_kv(&chunk.keyword, &text);
        }
    }
    for chunk in &info.compressed_latin1_text {
        if let Ok(text) = chunk.get_text() {
            check_kv(&chunk.keyword, &text);
        }
    }
    uri_ok && mtime_ok
}

/// Returns `true` if a matching Freedesktop failure marker exists for `(uri, mtime)`.
pub fn is_failed_thumbnail(cache_root: &Path, uri: &ScribaUri, mtime: u64) -> bool {
    let fail_path = failed_thumbnail_path(cache_root, uri);
    is_valid_cached_thumbnail(&fail_path, uri, mtime)
}

/// Records a 1x1 transparent PNG failure marker in `cache_root/fail/scriba-<version>/<md5>.png`.
pub fn write_failed_thumbnail(
    cache_root: &Path,
    uri: &ScribaUri,
    mtime: u64,
) -> Result<(), InteropError> {
    let dest = failed_thumbnail_path(cache_root, uri);
    let pixel = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 0])
        .ok_or_else(|| InteropError::Other("failed to allocate 1x1 marker".into()))?;
    write_png_with_metadata(&dest, &pixel, uri, mtime)
}

/// Atomically writes an RGBA PNG with Freedesktop `Thumb::URI` and `Thumb::MTime` chunks.
pub fn write_png_with_metadata(
    dest: &Path,
    img: &RgbaImage,
    uri: &ScribaUri,
    mtime: u64,
) -> Result<(), InteropError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let seq = NEXT_THUMB_TMP_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = dest.with_extension(format!("png.scriba-{}-{seq}.tmp", std::process::id()));
    let write_res = (|| -> Result<(), InteropError> {
        let file = File::create(&tmp)?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, img.width(), img.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("Thumb::URI".into(), uri.as_str().into())
            .map_err(|e| InteropError::Other(e.to_string()))?;
        encoder
            .add_text_chunk("Thumb::MTime".into(), mtime.to_string())
            .map_err(|e| InteropError::Other(e.to_string()))?;
        let mut png_writer = encoder
            .write_header()
            .map_err(|e| InteropError::Other(e.to_string()))?;
        png_writer
            .write_image_data(img.as_raw())
            .map_err(|e| InteropError::Other(e.to_string()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_thumbnail_marker_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let uri = ScribaUri::parse("file:///tmp/broken.png").unwrap();
        assert!(!is_failed_thumbnail(tmp.path(), &uri, 100));
        write_failed_thumbnail(tmp.path(), &uri, 100).unwrap();
        assert!(is_failed_thumbnail(tmp.path(), &uri, 100));
        assert!(!is_failed_thumbnail(tmp.path(), &uri, 101));
    }

    #[test]
    fn validates_itxt_thumbnail_metadata() {
        let tmp = tempfile::TempDir::new().unwrap();
        let uri = ScribaUri::parse("file:///tmp/itxt-sample.png").unwrap();
        let dest = tmp.path().join("thumb.png");
        {
            let file = File::create(&dest).unwrap();
            let mut encoder = png::Encoder::new(BufWriter::new(file), 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .add_itxt_chunk("Thumb::URI".into(), uri.as_str().into())
                .unwrap();
            encoder
                .add_itxt_chunk("Thumb::MTime".into(), "42".into())
                .unwrap();
            let mut w = encoder.write_header().unwrap();
            w.write_image_data(&[0, 0, 0, 255]).unwrap();
        }
        assert!(is_valid_cached_thumbnail(&dest, &uri, 42));
        assert!(!is_valid_cached_thumbnail(&dest, &uri, 43));
    }
}
