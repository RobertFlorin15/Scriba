use std::fs::{self, File};
use std::io::BufWriter;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use md5::{Digest, Md5};
use scriba_core::{InteropError, ScribaUri, ThumbnailSize};

/// Returns the Freedesktop thumbnail cache root (`$XDG_CACHE_HOME/thumbnails` or `~/.cache/thumbnails`).
pub fn thumbnails_cache_root() -> PathBuf {
    let cache_home = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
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

/// Validates an existing cached PNG thumbnail against `Thumb::URI` and `Thumb::MTime`.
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

    for chunk in &info.uncompressed_latin1_text {
        match chunk.keyword.as_str() {
            "Thumb::URI" => uri_ok = chunk.text == uri.as_str(),
            "Thumb::MTime" => mtime_ok = chunk.text == expected_mtime_str,
            _ => {}
        }
    }
    uri_ok && mtime_ok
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
    let tmp = dest.with_extension(format!("png.scriba-{}.tmp", std::process::id()));
    {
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
    }
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, dest)?;
    Ok(())
}
