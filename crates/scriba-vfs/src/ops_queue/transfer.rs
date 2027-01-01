use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rustix::fs::{copy_file_range, ioctl_ficlone};
use scriba_core::{ArchiveFormat, VfsError, archive_stem};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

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

/// Generates a collision-safe duplicate name in `parent`:
/// `{stem} (copy){ext}`, `{stem} (copy 2){ext}`, ...
pub fn unique_copy_destination(parent: &Path, name: &str, is_dir: bool) -> PathBuf {
    let (stem, ext) = if is_dir {
        (name, None)
    } else if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        (&name[..dot], Some(&name[dot + 1..]))
    } else {
        (name, None)
    };

    for n in 1u32.. {
        let next_name = match (n, ext) {
            (1, Some(e)) => format!("{stem} (copy).{e}"),
            (1, None) => format!("{stem} (copy)"),
            (k, Some(e)) => format!("{stem} (copy {k}).{e}"),
            (k, None) => format!("{stem} (copy {k})"),
        };
        let candidate = parent.join(next_name);
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("exhausted u32 copy suffix range")
}

/// Flushes dirty kernel buffers for the filesystem containing `dest_dir` (important for USB sticks).
pub fn sync_destination_fs(dest_dir: &Path) {
    match File::open(dest_dir) {
        Ok(dir_file) => {
            if let Err(err) = rustix::fs::syncfs(&dir_file) {
                tracing::debug!(path = %dest_dir.display(), error = %err, "syncfs failed");
            }
        }
        Err(err) => {
            tracing::debug!(path = %dest_dir.display(), error = %err, "failed to open destination dir for syncfs");
        }
    }
}

fn format_dest_io_error(dst: &Path, err: io::Error) -> VfsError {
    // EINVAL (22) on FAT32/exFAT commonly means characters forbidden by the target filesystem.
    if err.raw_os_error() == Some(22) {
        return VfsError::Io(format!(
            "Cannot create '{}': destination filesystem rejected the filename (FAT32/exFAT forbids : ? * \" < > | or trailing dots/spaces).",
            dst.display()
        ));
    }
    err.into()
}

/// Copies a regular file using Linux fast-paths (`ioctl_ficlone` -> `copy_file_range` -> buffered I/O).
pub fn copy_file_fast(
    src: &Path,
    dst: &Path,
    control: &OpControl,
    on_bytes: impl FnMut(u64),
) -> Result<u64, VfsError> {
    control.check_pause_or_cancel()?;
    let src_meta = fs::symlink_metadata(src)?;

    // Guard against self-overwrite which would truncate the source file to 0 bytes.
    if let Ok(dst_meta) = fs::symlink_metadata(dst)
        && src_meta.dev() == dst_meta.dev()
        && src_meta.ino() == dst_meta.ino()
    {
        return Ok(0);
    }

    if src_meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        if dst.exists() || fs::symlink_metadata(dst).is_ok() {
            let _ = fs::remove_file(dst);
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        match std::os::unix::fs::symlink(&target, dst) {
            Ok(()) => return Ok(0),
            Err(err)
                if matches!(err.raw_os_error(), Some(1 | 95))
                    || err.kind() == io::ErrorKind::Unsupported =>
            {
                // FAT32/exFAT do not support symlinks: dereference regular files, skip broken/dir links.
                if let Ok(target_meta) = fs::metadata(src)
                    && target_meta.file_type().is_file()
                {
                    tracing::warn!(
                        src = %src.display(),
                        dst = %dst.display(),
                        "destination filesystem does not support symlinks; copying target file contents"
                    );
                    return copy_regular_file(src, dst, &target_meta, control, on_bytes);
                }
                tracing::warn!(
                    src = %src.display(),
                    dst = %dst.display(),
                    "destination filesystem does not support symlinks; skipping symlink"
                );
                return Ok(0);
            }
            Err(err) => return Err(format_dest_io_error(dst, err)),
        }
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }

    copy_regular_file(src, dst, &src_meta, control, on_bytes)
}

fn copy_regular_file(
    src: &Path,
    dst: &Path,
    src_meta: &fs::Metadata,
    control: &OpControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<u64, VfsError> {
    let mut src_file = File::open(src)?;
    let mut dst_file = File::create(dst).map_err(|err| format_dest_io_error(dst, err))?;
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
                        return Err(format_dest_io_error(dst, err));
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
        if let Err(err) = dst_file.flush() {
            drop(dst_file);
            let _ = fs::remove_file(dst);
            return Err(format_dest_io_error(dst, err));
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

/// Extracts an archive into `dest_dir` using Nautilus-style smart anti-tarbomb placement:
/// - 0 items -> creates an empty `<stem>` folder
/// - 1 top-level item -> moves that item directly into `dest_dir` (no `foo/foo/` nesting)
/// - 2+ top-level items -> keeps them inside `<stem>` (never scatters loose files)
///
/// Always picks a collision-safe name (`name (2)`, `file (2).txt`, ...).
pub fn extract_archive(
    archive_path: &Path,
    dest_dir: &Path,
    control: &OpControl,
    mut on_item: impl FnMut(&str, u64),
) -> Result<PathBuf, VfsError> {
    control.check_pause_or_cancel()?;
    fs::create_dir_all(dest_dir)?;

    let orig_name = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".to_string());
    let name_lower = orig_name.to_ascii_lowercase();

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = dest_dir.join(format!(".scriba-extract-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&staging)?;

    let extract_res = if name_lower.ends_with(".zip") {
        extract_zip(archive_path, &staging, control, &mut on_item)
    } else if name_lower.ends_with(".tar.gz") || name_lower.ends_with(".tgz") {
        let file = File::open(archive_path)?;
        let gz = GzDecoder::new(file);
        extract_tar_reader(gz, &staging, control, &mut on_item)
    } else if name_lower.ends_with(".tar") {
        let file = File::open(archive_path)?;
        extract_tar_reader(file, &staging, control, &mut on_item)
    } else if name_lower.ends_with(".tar.xz")
        || name_lower.ends_with(".txz")
        || name_lower.ends_with(".tar.bz2")
        || name_lower.ends_with(".tbz2")
        || name_lower.ends_with(".tar.zst")
        || name_lower.ends_with(".tzst")
        || name_lower.ends_with(".tar.lzma")
        || name_lower.ends_with(".tlz")
    {
        extract_with_tar_cli(archive_path, &staging, &orig_name, &mut on_item)
    } else if name_lower.ends_with(".gz") {
        extract_single_gz(archive_path, &staging, &orig_name, &mut on_item)
    } else if name_lower.ends_with(".7z") {
        extract_with_7z(
            archive_path,
            &staging,
            &orig_name,
            "Install p7zip-full (7z) to extract .7z archives",
            &mut on_item,
        )
    } else if name_lower.ends_with(".rar") {
        extract_rar(archive_path, &staging, &orig_name, &mut on_item)
    } else {
        Err(VfsError::Other(format!(
            "unsupported archive format: {name_lower}"
        )))
    };

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }

    match finalize_extraction(&staging, dest_dir, &orig_name) {
        Ok(target) => Ok(target),
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            Err(err)
        }
    }
}

fn finalize_extraction(staging: &Path, dest_dir: &Path, orig_name: &str) -> Result<PathBuf, VfsError> {
    let mut children = Vec::new();
    for entry in fs::read_dir(staging)? {
        children.push(entry?);
    }

    match children.len() {
        0 => {
            let _ = fs::remove_dir_all(staging);
            let target = unique_destination_path(dest_dir, &archive_stem(orig_name), true);
            fs::create_dir_all(&target)?;
            Ok(target)
        }
        1 => {
            let entry = &children[0];
            let entry_path = entry.path();
            let is_dir = entry_path.is_dir();
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            let target = unique_destination_path(dest_dir, &entry_name, is_dir);
            fs::rename(&entry_path, &target)?;
            let _ = fs::remove_dir_all(staging);
            Ok(target)
        }
        _ => {
            let target = unique_destination_path(dest_dir, &archive_stem(orig_name), true);
            fs::rename(staging, &target)?;
            Ok(target)
        }
    }
}

fn unique_destination_path(parent: &Path, name: &str, is_dir: bool) -> PathBuf {
    let candidate = parent.join(name);
    if !candidate.exists() {
        return candidate;
    }

    let (stem, ext) = if is_dir {
        (name, None)
    } else if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        (&name[..dot], Some(&name[dot + 1..]))
    } else {
        (name, None)
    };

    for n in 2u32.. {
        let next_name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let next = parent.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    unreachable!("exhausted u32 suffix range")
}

fn extract_single_gz(
    archive_path: &Path,
    staging: &Path,
    orig_name: &str,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let out_name = archive_stem(orig_name);
    let out_path = staging.join(&out_name);
    let file = File::open(archive_path)?;
    let mut gz = GzDecoder::new(file);
    let mut out = File::create(&out_path)?;
    let bytes = io::copy(&mut gz, &mut out)?;
    on_item(&out_name, bytes);
    Ok(())
}

fn extract_with_tar_cli(
    archive_path: &Path,
    staging: &Path,
    orig_name: &str,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let out = Command::new("tar")
        .arg("-xf")
        .arg(archive_path)
        .arg("-C")
        .arg(staging)
        .output()
        .map_err(|e| VfsError::Other(format!("failed to run tar: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(VfsError::Other(if stderr.is_empty() {
            format!("tar extraction failed for {orig_name}")
        } else {
            stderr
        }));
    }
    on_item(orig_name, 0);
    Ok(())
}

fn extract_with_7z(
    archive_path: &Path,
    staging: &Path,
    orig_name: &str,
    missing_hint: &str,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let out_arg = format!("-o{}", staging.display());
    for bin in ["7z", "7zz"] {
        match Command::new(bin)
            .args(["x", "-y", &out_arg])
            .arg(archive_path)
            .output()
        {
            Ok(out) if out.status.success() => {
                on_item(orig_name, 0);
                return Ok(());
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(VfsError::Other(if stderr.is_empty() {
                    format!("{bin} extraction failed for {orig_name}")
                } else {
                    stderr
                }));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(VfsError::Other(format!("failed to run {bin}: {e}"))),
        }
    }
    Err(VfsError::Other(missing_hint.to_string()))
}

fn extract_rar(
    archive_path: &Path,
    staging: &Path,
    orig_name: &str,
    on_item: &mut impl FnMut(&str, u64),
) -> Result<(), VfsError> {
    let mut dest_with_sep = staging.to_string_lossy().into_owned();
    if !dest_with_sep.ends_with('/') {
        dest_with_sep.push('/');
    }
    match Command::new("unrar")
        .args(["x", "-o+"])
        .arg(archive_path)
        .arg(&dest_with_sep)
        .output()
    {
        Ok(out) if out.status.success() => {
            on_item(orig_name, 0);
            return Ok(());
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(VfsError::Other(if stderr.is_empty() {
                format!("unrar extraction failed for {orig_name}")
            } else {
                stderr
            }));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(VfsError::Other(format!("failed to run unrar: {e}"))),
    }

    extract_with_7z(
        archive_path,
        staging,
        orig_name,
        "Install unrar or p7zip-full to extract .rar archives",
        on_item,
    )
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

fn unique_archive_path(archive_path: &Path, format: ArchiveFormat) -> PathBuf {
    if !archive_path.exists() {
        return archive_path.to_path_buf();
    }
    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let fname = archive_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("archive{}", format.extension()));
    let ext = format.extension();
    let stem = fname
        .strip_suffix(ext)
        .or_else(|| {
            fname
                .to_ascii_lowercase()
                .strip_suffix(ext)
                .map(|p| &fname[..p.len()])
        })
        .unwrap_or(&fname);
    for n in 2..=10_000 {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem} (copy){ext}"))
}

/// Compresses one or more local files/directories into a collision-safe `.zip` or `.tar.gz` archive.
pub fn compress_sources(
    sources: &[PathBuf],
    archive_path: &Path,
    format: ArchiveFormat,
    control: &OpControl,
    mut on_progress: impl FnMut(&str, u64, usize),
) -> Result<PathBuf, VfsError> {
    if sources.is_empty() {
        return Err(VfsError::Other("no sources to compress".into()));
    }
    if let Some(parent) = archive_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let out_path = unique_archive_path(archive_path, format);
    let res = match format {
        ArchiveFormat::Zip => compress_zip(sources, &out_path, control, &mut on_progress),
        ArchiveFormat::TarGz => compress_tar_gz(sources, &out_path, control, &mut on_progress),
    };
    if let Err(err) = res {
        let _ = fs::remove_file(&out_path);
        return Err(err);
    }
    Ok(out_path)
}

fn collect_relative_entries(sources: &[PathBuf]) -> Vec<(PathBuf, PathBuf, bool)> {
    let mut out = Vec::new();
    for src in sources {
        let Some(root_name) = src.file_name() else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(src) else {
            continue;
        };
        let rel_root = PathBuf::from(root_name);
        if meta.file_type().is_dir() {
            out.push((src.clone(), rel_root.clone(), true));
            let mut stack = vec![(src.clone(), rel_root)];
            while let Some((dir, rel_dir)) = stack.pop() {
                let Ok(rd) = fs::read_dir(&dir) else {
                    continue;
                };
                for item in rd.flatten() {
                    let p = item.path();
                    let rel = rel_dir.join(item.file_name());
                    let Ok(m) = fs::symlink_metadata(&p) else {
                        continue;
                    };
                    if m.file_type().is_dir() {
                        out.push((p.clone(), rel.clone(), true));
                        stack.push((p, rel));
                    } else if m.file_type().is_file() {
                        out.push((p, rel, false));
                    }
                }
            }
        } else if meta.file_type().is_file() {
            out.push((src.clone(), rel_root, false));
        }
    }
    out
}

fn compress_zip(
    sources: &[PathBuf],
    out_path: &Path,
    control: &OpControl,
    on_progress: &mut impl FnMut(&str, u64, usize),
) -> Result<(), VfsError> {
    let file = File::create(out_path)?;
    let mut writer = zip::ZipWriter::new(file);
    let entries = collect_relative_entries(sources);
    let mut bytes_done = 0u64;
    let mut items_done = 0usize;

    for (abs, rel, is_dir) in entries {
        control.check_pause_or_cancel()?;
        let name = rel.to_string_lossy().replace('\\', "/");
        if is_dir {
            let dir_name = if name.ends_with('/') {
                name
            } else {
                format!("{name}/")
            };
            writer
                .add_directory(&dir_name, zip::write::SimpleFileOptions::default())
                .map_err(|e| VfsError::Other(e.to_string()))?;
            items_done += 1;
            on_progress(&dir_name, bytes_done, items_done);
        } else {
            let mut opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            if let Ok(meta) = fs::metadata(&abs) {
                opts = opts.unix_permissions(meta.permissions().mode());
            }
            writer
                .start_file(&name, opts)
                .map_err(|e| VfsError::Other(e.to_string()))?;
            let mut src_f = File::open(&abs)?;
            let copied = io::copy(&mut src_f, &mut writer)?;
            bytes_done = bytes_done.saturating_add(copied);
            items_done += 1;
            on_progress(&name, bytes_done, items_done);
        }
    }

    writer
        .finish()
        .map_err(|e| VfsError::Other(e.to_string()))?;
    Ok(())
}

fn compress_tar_gz(
    sources: &[PathBuf],
    out_path: &Path,
    control: &OpControl,
    on_progress: &mut impl FnMut(&str, u64, usize),
) -> Result<(), VfsError> {
    let file = File::create(out_path)?;
    let enc = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(enc);
    let entries = collect_relative_entries(sources);
    let mut bytes_done = 0u64;
    let mut items_done = 0usize;

    for (abs, rel, is_dir) in entries {
        control.check_pause_or_cancel()?;
        let name = rel.to_string_lossy().into_owned();
        if is_dir {
            builder.append_dir(&rel, &abs)?;
        } else {
            let mut src_f = File::open(&abs)?;
            let meta = src_f.metadata()?;
            builder.append_file(&rel, &mut src_f)?;
            bytes_done = bytes_done.saturating_add(meta.len());
        }
        items_done += 1;
        on_progress(&name, bytes_done, items_done);
    }

    let enc = builder.into_inner()?;
    enc.finish()?;
    Ok(())
}
