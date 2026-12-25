use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

use flate2::read::GzDecoder;
use rustix::fs::{copy_file_range, ioctl_ficlone};
use scriba_core::VfsError;

const COPY_CHUNK_BYTES: usize = 256 * 1024;

/// Shared pause/cancel coordination handle for an active file operation.
pub struct OpControl {
    pub paused: (Mutex<bool>, Condvar),
    pub cancelled: AtomicBool,
}

impl Default for OpControl {
    fn default() -> Self {
        Self::new()
    }
}

impl OpControl {
    pub fn new() -> Self {
        Self {
            paused: (Mutex::new(false), Condvar::new()),
            cancelled: AtomicBool::new(false),
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let (lock, cvar) = &self.paused;
        if let Ok(mut guard) = lock.lock() {
            *guard = paused;
            cvar.notify_all();
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.set_paused(false);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn check_pause_or_cancel(&self) -> Result<(), VfsError> {
        if self.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        let (lock, cvar) = &self.paused;
        if let Ok(mut guard) = lock.lock() {
            while *guard {
                if self.is_cancelled() {
                    return Err(VfsError::Cancelled);
                }
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return Err(VfsError::Cancelled),
                };
            }
        }
        if self.is_cancelled() {
            return Err(VfsError::Cancelled);
        }
        Ok(())
    }
}

/// Copies a regular file using Linux fast-paths (`ioctl_ficlone` -> `copy_file_range` -> buffered I/O).
pub fn copy_file_fast(
    src: &Path,
    dst: &Path,
    control: &OpControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<u64, VfsError> {
    control.check_pause_or_cancel()?;
    let src_meta = fs::symlink_metadata(src)?;
    if src_meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        if dst.exists() || fs::symlink_metadata(dst).is_ok() {
            let _ = fs::remove_file(dst);
        }
        std::os::unix::fs::symlink(target, dst)?;
        return Ok(0);
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut src_file = File::open(src)?;
    let mut dst_file = File::create(dst)?;
    let total_len = src_meta.len();

    // Fast-path 1: instant CoW reflink (btrfs, xfs, etc.)
    if ioctl_ficlone(&dst_file, &src_file).is_ok() {
        let _ = dst_file.set_permissions(src_meta.permissions());
        on_bytes(total_len);
        return Ok(total_len);
    }

    // Fast-path 2: zero-copy kernel `copy_file_range` in 256 KiB chunks.
    let mut copied = 0u64;
    let mut use_fallback = false;
    while copied < total_len {
        if let Err(err) = control.check_pause_or_cancel() {
            drop(dst_file);
            let _ = fs::remove_file(dst);
            return Err(err);
        }
        let chunk = (total_len - copied).min(COPY_CHUNK_BYTES as u64) as usize;
        match copy_file_range(&src_file, None, &dst_file, None, chunk) {
            Ok(0) => break,
            Ok(n) => {
                copied += n as u64;
                on_bytes(n as u64);
            }
            Err(_) => {
                use_fallback = true;
                break;
            }
        }
    }

    // Fallback: standard buffered read/write loop (for virtual/cross-FS mounts).
    if use_fallback {
        let mut buf = vec![0u8; COPY_CHUNK_BYTES];
        loop {
            if let Err(err) = control.check_pause_or_cancel() {
                drop(dst_file);
                let _ = fs::remove_file(dst);
                return Err(err);
            }
            match src_file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(err) = dst_file.write_all(&buf[..n]) {
                        drop(dst_file);
                        let _ = fs::remove_file(dst);
                        return Err(err.into());
                    }
                    copied += n as u64;
                    on_bytes(n as u64);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    drop(dst_file);
                    let _ = fs::remove_file(dst);
                    return Err(err.into());
                }
            }
        }
    }

    let _ = dst_file.set_permissions(src_meta.permissions());
    Ok(copied)
}

/// Computes total byte size and item count for a list of local source paths.
pub fn measure_sources(sources: &[PathBuf]) -> (u64, usize) {
    let mut bytes = 0u64;
    let mut items = 0usize;
    for src in sources {
        measure_one(src, &mut bytes, &mut items);
    }
    (bytes, items)
}

fn measure_one(path: &Path, bytes: &mut u64, items: &mut usize) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    *items += 1;
    if meta.file_type().is_dir() {
        if let Ok(rd) = fs::read_dir(path) {
            for entry in rd.flatten() {
                measure_one(&entry.path(), bytes, items);
            }
        }
    } else {
        *bytes += meta.len();
    }
}

/// Extracts `.zip`, `.tar`, `.tar.gz`, or `.tgz` safely (rejecting path traversal).
pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    control: &OpControl,
    mut on_item: impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    control.check_pause_or_cancel()?;
    fs::create_dir_all(dest_dir)?;

    let name_lower = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if name_lower.ends_with(".zip") {
        extract_zip(archive_path, dest_dir, control, &mut on_item)
    } else if name_lower.ends_with(".tar.gz") || name_lower.ends_with(".tgz") {
        let file = File::open(archive_path)?;
        let gz = GzDecoder::new(file);
        extract_tar_reader(gz, dest_dir, control, &mut on_item)
    } else if name_lower.ends_with(".tar") {
        let file = File::open(archive_path)?;
        extract_tar_reader(file, dest_dir, control, &mut on_item)
    } else {
        Err(VfsError::Other(format!(
            "unsupported archive format: {name_lower}"
        )))
    }
}

fn sanitize_relative_path(entry_path: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in entry_path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn extract_zip(
    archive_path: &Path,
    dest_dir: &Path,
    control: &OpControl,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| VfsError::Other(e.to_string()))?;

    for i in 0..archive.len() {
        control.check_pause_or_cancel()?;
        let mut entry = archive
            .by_index(i)
            .map_err(|e| VfsError::Other(e.to_string()))?;
        let Some(rel) = entry
            .enclosed_name()
            .as_deref()
            .and_then(sanitize_relative_path)
        else {
            continue;
        };
        let out_path = dest_dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            on_item(&rel.to_string_lossy(), 0);
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            let bytes = io::copy(&mut entry, &mut out)?;
            on_item(&rel.to_string_lossy(), bytes);
        }
    }
    Ok(())
}

fn extract_tar_reader<R: Read>(
    reader: R,
    dest_dir: &Path,
    control: &OpControl,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive.entries()?;
    for entry_res in entries {
        control.check_pause_or_cancel()?;
        let mut entry = entry_res?;
        let raw_path = entry.path()?.into_owned();
        let Some(rel) = sanitize_relative_path(&raw_path) else {
            continue;
        };
        let out_path = dest_dir.join(&rel);
        let size = entry.size();
        let etype = entry.header().entry_type();
        if etype.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else if etype.is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.unpack(&out_path)?;
        }
        on_item(&rel.to_string_lossy(), size);
    }
    Ok(())
}
