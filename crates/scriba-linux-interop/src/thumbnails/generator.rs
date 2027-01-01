use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};
use scriba_core::{InteropError, ScribaUri, ThumbnailSize};

use crate::thumbnails::cache::{
    is_failed_thumbnail, is_valid_cached_thumbnail, thumbnail_cache_path, thumbnails_cache_root,
    write_failed_thumbnail, write_png_with_metadata,
};
use crate::xdg::mime_apps::detect_mime;

static NEXT_EXT_TMP_ID: AtomicU64 = AtomicU64::new(1);
const EXT_THUMBNAILER_TIMEOUT: Duration = Duration::from_secs(10);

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

        let Some(local_path) = uri.to_local_path() else {
            return Ok(None);
        };
        // Never thumbnail files inside the thumbnail cache itself.
        if local_path.starts_with(&self.cache_root) {
            return Ok(None);
        }
        if !local_path.is_file() {
            return Ok(None);
        }

        let cache_path = thumbnail_cache_path(&self.cache_root, uri, size);
        if is_valid_cached_thumbnail(&cache_path, uri, mtime) {
            return Ok(Some(cache_path));
        }

        // Reuse `large` (256px) when `normal` (128px) is requested, but never
        // return a smaller `normal` thumbnail when `large` is requested.
        if size == ThumbnailSize::Normal {
            let large_path = thumbnail_cache_path(&self.cache_root, uri, ThumbnailSize::Large);
            if is_valid_cached_thumbnail(&large_path, uri, mtime) {
                return Ok(Some(large_path));
            }
        }

        if is_failed_thumbnail(&self.cache_root, uri, mtime) {
            return Ok(None);
        }

        let max_dim = match size {
            ThumbnailSize::Normal => 128,
            ThumbnailSize::Large => 256,
        };

        if is_builtin_image(&local_path) {
            let decode_res = (|| -> Result<DynamicImage, image::ImageError> {
                let reader = ImageReader::open(&local_path)?.with_guessed_format()?;
                let mut decoder = reader.into_decoder()?;
                let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
                let mut img = DynamicImage::from_decoder(decoder)?;
                img.apply_orientation(orientation);
                Ok(img)
            })();
            let img = match decode_res {
                Ok(i) => i,
                Err(err) => {
                    let _ = write_failed_thumbnail(&self.cache_root, uri, mtime);
                    return Err(InteropError::Other(format!("decode image failed: {err}")));
                }
            };
            let resized = if img.width() > max_dim || img.height() > max_dim {
                img.resize(max_dim, max_dim, FilterType::Triangle)
            } else {
                img
            };
            let thumb = resized.to_rgba8();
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
        if let Some(exec_tpl) = self.thumbnailers.get(&mime) {
            if self.run_external_thumbnailer(exec_tpl, uri, &local_path, &cache_path, max_dim, mtime)
            {
                return Ok(Some(cache_path));
            }
            let _ = write_failed_thumbnail(&self.cache_root, uri, mtime);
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
        let seq = NEXT_EXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let tmp_out = cache_path.with_extension(format!("ext-{}-{seq}.png", std::process::id()));
        if let Some(parent) = cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let tokens = parse_exec_tokens(exec_tpl, uri, local_path, &tmp_out, max_dim);
        let Some((program, args)) = tokens.split_first() else {
            return false;
        };

        let prog_basename = Path::new(program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(program);
        let self_sandboxes = prog_basename.contains("glycin");

        let mut cmd = if self.has_bwrap && !self_sandboxes {
            let bind_dir = cache_path.parent().unwrap_or_else(|| Path::new("/tmp"));
            let mut c = Command::new("/usr/bin/bwrap");
            c.args(["--unshare-net", "--ro-bind", "/", "/", "--tmpfs", "/tmp"])
                .arg("--bind")
                .arg(bind_dir)
                .arg(bind_dir)
                .args(["--dev", "/dev", "--proc", "/proc", "--die-with-parent", program])
                .args(args);
            c
        } else {
            let mut c = Command::new(program);
            c.args(args);
            c
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let ok = run_child_with_timeout(cmd, EXT_THUMBNAILER_TIMEOUT) && tmp_out.is_file();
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

fn run_child_with_timeout(mut cmd: Command, timeout: Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn parse_exec_tokens(
    exec_tpl: &str,
    uri: &ScribaUri,
    local_path: &Path,
    tmp_out: &Path,
    max_dim: u32,
) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    let mut cur = String::new();
    let mut chars = exec_tpl.chars().peekable();
    let mut quote: Option<char> = None;

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            Some(_) => cur.push(ch),
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        raw_tokens.push(std::mem::take(&mut cur));
                    }
                }
                other => cur.push(other),
            },
        }
    }
    if !cur.is_empty() {
        raw_tokens.push(cur);
    }

    let local_str = local_path.to_string_lossy();
    let tmp_str = tmp_out.to_string_lossy();
    let dim_str = max_dim.to_string();

    raw_tokens
        .into_iter()
        .map(|tok| {
            let mut out = String::with_capacity(tok.len());
            let mut it = tok.chars().peekable();
            while let Some(ch) = it.next() {
                if ch == '%'
                    && let Some(&spec) = it.peek()
                {
                    match spec {
                        'u' => {
                            out.push_str(uri.as_str());
                            it.next();
                        }
                        'i' => {
                            out.push_str(&local_str);
                            it.next();
                        }
                        'o' => {
                            out.push_str(&tmp_str);
                            it.next();
                        }
                        's' => {
                            out.push_str(&dim_str);
                            it.next();
                        }
                        '%' => {
                            out.push('%');
                            it.next();
                        }
                        _ => out.push(ch),
                    }
                } else {
                    out.push(ch);
                }
            }
            out
        })
        .collect()
}

fn is_executable_available(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.is_absolute() {
        return fs::metadata(p).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0));
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        fs::metadata(candidate).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
    })
}

fn thumbnailer_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        });
    if let Some(dh) = data_home {
        dirs.push(dh.join("thumbnailers"));
    }
    dirs.push(PathBuf::from("/usr/local/share/thumbnailers"));
    dirs.push(PathBuf::from("/usr/share/thumbnailers"));
    dirs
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
    for dir in thumbnailer_dirs() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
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
            let mut try_exec = None;
            let mut mimes = Vec::new();
            for line in contents.lines() {
                let trimmed = line.trim();
                if let Some(v) = trimmed.strip_prefix("TryExec=") {
                    try_exec = Some(v.trim().to_string());
                } else if let Some(v) = trimmed.strip_prefix("Exec=") {
                    exec = Some(v.trim().to_string());
                } else if let Some(v) = trimmed.strip_prefix("MimeType=") {
                    mimes.extend(v.split(';').filter(|s| !s.is_empty()).map(ToOwned::to_owned));
                }
            }
            if let Some(te) = try_exec
                && !te.is_empty()
                && !is_executable_available(&te)
            {
                continue;
            }
            if let Some(exec_cmd) = exec {
                for mime in mimes {
                    map.entry(mime).or_insert_with(|| exec_cmd.clone());
                }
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

        // Large must NOT reuse the smaller Normal thumbnail.
        let large_path = svc
            .fetch_or_generate(&uri, 1_700_000_000, ThumbnailSize::Large, 2)
            .unwrap()
            .expect("expected generated large thumbnail");
        assert_ne!(large_path, thumb_path);

        // Stale epoch is dropped immediately.
        let skipped = svc
            .fetch_or_generate(&uri, 1_700_000_000, ThumbnailSize::Large, 0)
            .unwrap();
        assert!(skipped.is_none());
    }

    #[test]
    fn skips_upscaling_and_prevents_self_thumbnailing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cache_root = tmp.path().join("cache");
        let small_png = tmp.path().join("tiny.png");
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_fn(40, 20, |_, _| Rgba([10, 20, 30, 255]));
        img.save(&small_png).unwrap();

        let svc = ThumbnailService::with_cache_root(cache_root.clone());
        let thumb_path = svc
            .fetch_or_generate(
                &ScribaUri::from_local_path(&small_png),
                100,
                ThumbnailSize::Large,
                1,
            )
            .unwrap()
            .unwrap();
        let out = image::open(&thumb_path).unwrap();
        assert_eq!((out.width(), out.height()), (40, 20));

        // Requesting thumbnail for a file inside cache_root returns None.
        let self_res = svc
            .fetch_or_generate(
                &ScribaUri::from_local_path(&thumb_path),
                100,
                ThumbnailSize::Normal,
                2,
            )
            .unwrap();
        assert!(self_res.is_none());
    }

    #[test]
    fn parses_quoted_exec_template_with_spaces() {
        let uri = ScribaUri::parse("file:///tmp/my%20pic.svg").unwrap();
        let tokens = parse_exec_tokens(
            "/usr/bin/tool --size=%s \"%i\" '%o' %%",
            &uri,
            Path::new("/tmp/my pic.svg"),
            Path::new("/cache/out file.png"),
            256,
        );
        assert_eq!(
            tokens,
            vec![
                "/usr/bin/tool",
                "--size=256",
                "/tmp/my pic.svg",
                "/cache/out file.png",
                "%",
            ]
        );
    }
}
