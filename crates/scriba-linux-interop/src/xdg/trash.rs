use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{Local, NaiveDateTime, TimeZone};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use scriba_core::{
    BoxFuture, DirStream, FileKind, InteropError, ScribaUri, VfsEntry, VfsError, VfsProvider,
    WatchStream,
};

const TRASH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Returns the user's home trash directory (`$XDG_DATA_HOME/Trash` or `~/.local/share/Trash`).
pub fn home_trash_dir() -> PathBuf {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/"));
            home.join(".local").join("share")
        });
    data_home.join("Trash")
}

/// Ensures `<trash_root>/files` and `<trash_root>/info` exist with mode `0o700`.
fn ensure_trash_subdirs(trash_root: &Path) -> Result<(PathBuf, PathBuf), InteropError> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir)?;
    fs::create_dir_all(&info_dir)?;
    let _ = fs::set_permissions(trash_root, fs::Permissions::from_mode(0o700));
    let _ = fs::set_permissions(&files_dir, fs::Permissions::from_mode(0o700));
    let _ = fs::set_permissions(&info_dir, fs::Permissions::from_mode(0o700));
    Ok((files_dir, info_dir))
}

/// Returns all active trash roots visible to the current user (home trash + mounted top-level trashes).
pub fn all_trash_roots() -> Vec<PathBuf> {
    let uid = current_uid();
    let home = home_trash_dir();
    let mut roots = vec![home.clone()];

    for mount in mounted_roots() {
        let shared = mount.join(".Trash").join(uid.to_string());
        if is_valid_shared_trash(&mount.join(".Trash")) && shared.is_dir() && !roots.contains(&shared)
        {
            roots.push(shared);
            continue;
        }
        let per_user = mount.join(format!(".Trash-{uid}"));
        if per_user.is_dir() && !roots.contains(&per_user) {
            roots.push(per_user);
        }
    }
    roots
}

fn current_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

fn is_valid_shared_trash(dot_trash: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(dot_trash) else {
        return false;
    };
    meta.file_type().is_dir() && (meta.mode() & 0o1000) != 0
}

fn mounted_roots() -> Vec<PathBuf> {
    let Ok(content) = fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let mut mounts = Vec::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        let mp = unescape_mount_path(fields[4]);
        let path = PathBuf::from(mp);
        if path != Path::new("/") && path.exists() {
            mounts.push(path);
        }
    }
    mounts
}

fn unescape_mount_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Finds the best trash root for a source path (preferring same-device per-mount trash).
fn select_trash_root_for(src: &Path, fallback_home: &Path) -> PathBuf {
    let Ok(src_meta) = fs::symlink_metadata(src) else {
        return fallback_home.to_path_buf();
    };
    let src_dev = src_meta.dev();
    if let Ok(home_parent_meta) = fallback_home
        .parent()
        .map(fs::metadata)
        .unwrap_or_else(|| fs::metadata("/"))
        && home_parent_meta.dev() == src_dev
    {
        return fallback_home.to_path_buf();
    }

    let uid = current_uid();
    let mut best_mount: Option<PathBuf> = None;
    for mount in mounted_roots() {
        if src.starts_with(&mount)
            && let Ok(mm) = fs::metadata(&mount)
            && mm.dev() == src_dev
        {
            match &best_mount {
                Some(prev) if prev.as_os_str().len() >= mount.as_os_str().len() => {}
                _ => best_mount = Some(mount),
            }
        }
    }

    if let Some(mount) = best_mount {
        let shared_parent = mount.join(".Trash");
        if is_valid_shared_trash(&shared_parent) {
            let candidate = shared_parent.join(uid.to_string());
            if ensure_trash_subdirs(&candidate).is_ok() {
                return candidate;
            }
        }
        let per_user = mount.join(format!(".Trash-{uid}"));
        if ensure_trash_subdirs(&per_user).is_ok() {
            return per_user;
        }
    }

    fallback_home.to_path_buf()
}

/// Moves `uris` to the XDG Trash (using an explicit trash root when testing).
pub fn trash_files(uris: &[ScribaUri]) -> Result<(), InteropError> {
    let home = home_trash_dir();
    for uri in uris {
        let path = uri
            .to_local_path()
            .ok_or_else(|| InteropError::Unsupported(format!("cannot trash non-local URI: {uri}")))?;
        let trash_root = select_trash_root_for(&path, &home);
        trash_single_into(&path, &trash_root, true)?;
    }
    Ok(())
}

/// Moves a single local path into a specific XDG trash directory.
pub fn trash_single_into(
    src: &Path,
    trash_root: &Path,
    store_absolute_path: bool,
) -> Result<String, InteropError> {
    if !src.exists() && fs::symlink_metadata(src).is_err() {
        return Err(InteropError::NotFound(src.display().to_string()));
    }
    let (files_dir, info_dir) = ensure_trash_subdirs(trash_root)?;
    let orig_name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| InteropError::Other(format!("cannot trash root path: {}", src.display())))?;

    let (trash_id, dest_file, info_file) = reserve_trash_id(&orig_name, &files_dir, &info_dir)?;

    let recorded_path = if store_absolute_path {
        src.to_path_buf()
    } else if let Some(mount) = trash_root.parent() {
        src.strip_prefix(mount).unwrap_or(src).to_path_buf()
    } else {
        src.to_path_buf()
    };

    let recorded_str = recorded_path.to_string_lossy();
    let encoded_path = utf8_percent_encode(&recorded_str, TRASH_ENCODE_SET);
    let deletion_date = Local::now().format("%Y-%m-%dT%H:%M:%S");
    let info_contents = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");

    let tmp_info = info_file.with_extension("trashinfo.tmp");
    fs::write(&tmp_info, info_contents)?;
    fs::rename(&tmp_info, &info_file)?;

    if let Err(err) = fs::rename(src, &dest_file) {
        // Cross-device fallback: copy + remove.
        if err.raw_os_error() == Some(18) {
            copy_recursive(src, &dest_file)?;
            remove_any(src)?;
        } else {
            let _ = fs::remove_file(&info_file);
            return Err(err.into());
        }
    }

    Ok(trash_id)
}

fn reserve_trash_id(
    orig_name: &str,
    files_dir: &Path,
    info_dir: &Path,
) -> Result<(String, PathBuf, PathBuf), InteropError> {
    let mut attempt = 1usize;
    loop {
        let candidate = if attempt == 1 {
            orig_name.to_string()
        } else if let Some((stem, ext)) = orig_name.rsplit_once('.')
            && !stem.is_empty()
        {
            format!("{stem}.{attempt}.{ext}")
        } else {
            format!("{orig_name}.{attempt}")
        };

        let dest_file = files_dir.join(&candidate);
        let info_file = info_dir.join(format!("{candidate}.trashinfo"));
        if !dest_file.exists() && fs::symlink_metadata(&dest_file).is_err() && !info_file.exists() {
            return Ok((candidate, dest_file, info_file));
        }
        attempt += 1;
        if attempt > 100_000 {
            return Err(InteropError::Other(
                "could not allocate unique trash filename".into(),
            ));
        }
    }
}

fn parse_trashinfo(contents: &str) -> Option<(String, Option<SystemTime>)> {
    let mut path_raw = None;
    let mut date_raw = None;
    for line in contents.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("Path=") {
            path_raw = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
        } else if let Some(v) = trimmed.strip_prefix("DeletionDate=") {
            date_raw = Some(v.to_string());
        }
    }
    let path = path_raw?;
    let deleted_at = date_raw.and_then(|s| {
        NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S")
            .ok()
            .and_then(|ndt| Local.from_local_datetime(&ndt).single())
            .map(SystemTime::from)
    });
    Some((path, deleted_at))
}

/// Lists trash entries across all active trash roots.
pub fn list_trash_entries() -> Result<Vec<VfsEntry>, InteropError> {
    let mut entries = Vec::new();
    for (root_ix, root) in all_trash_roots().into_iter().enumerate() {
        list_trash_entries_from(&root, root_ix, &mut entries)?;
    }
    Ok(entries)
}

pub fn list_trash_entries_from(
    trash_root: &Path,
    root_ix: usize,
    out: &mut Vec<VfsEntry>,
) -> Result<(), InteropError> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    if !files_dir.is_dir() {
        return Ok(());
    }

    for item in fs::read_dir(&files_dir)? {
        let Ok(de) = item else { continue };
        let name = de.file_name().to_string_lossy().into_owned();
        let file_path = de.path();
        let Ok(meta) = fs::symlink_metadata(&file_path) else {
            continue;
        };
        let info_path = info_dir.join(format!("{name}.trashinfo"));
        let (orig_path, deleted_at) = fs::read_to_string(&info_path)
            .ok()
            .and_then(|c| parse_trashinfo(&c))
            .unwrap_or_else(|| (String::new(), None));

        let display_name = Path::new(&orig_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty());

        let kind = if meta.file_type().is_dir() {
            FileKind::Directory
        } else if meta.file_type().is_symlink() {
            FileKind::Symlink {
                target_is_dir: false,
                broken: false,
            }
        } else {
            FileKind::File
        };

        let encoded_id = utf8_percent_encode(&name, TRASH_ENCODE_SET);
        let uri_str = if root_ix == 0 {
            format!("trash:///{encoded_id}")
        } else {
            format!("trash:///{root_ix}:{encoded_id}")
        };
        let Ok(uri) = ScribaUri::parse(&uri_str) else {
            continue;
        };

        out.push(VfsEntry {
            uri,
            name: display_name.clone().unwrap_or_else(|| name.clone()),
            display_name,
            kind,
            size: if kind == FileKind::Directory {
                0
            } else {
                meta.len()
            },
            modified: deleted_at.or_else(|| meta.modified().ok()),
            accessed: meta.accessed().ok(),
            created: meta.created().ok(),
            mime_type: None,
            icon_name: None,
            is_hidden: false,
            is_readable: true,
            is_writable: true,
            unix_mode: Some(meta.mode()),
            symlink_target: None,
            trash_orig_path: if orig_path.is_empty() {
                None
            } else {
                Some(orig_path)
            },
            trash_deleted_at: deleted_at,
        });
    }
    Ok(())
}

/// Restores one or more `trash:///` URIs back to their original paths.
pub fn restore_trashed(trash_uris: &[ScribaUri]) -> Result<(), InteropError> {
    let roots = all_trash_roots();
    for uri in trash_uris {
        let Some(rest) = uri.as_str().strip_prefix("trash:///") else {
            continue;
        };
        let (root_ix, encoded_name) = match rest.split_once(':') {
            Some((ix, name)) => (ix.parse::<usize>().unwrap_or(0), name),
            None => (0, rest),
        };
        let Some(root) = roots.get(root_ix) else {
            continue;
        };
        let name = percent_decode_str(encoded_name)
            .decode_utf8_lossy()
            .into_owned();
        restore_single_from(root, &name)?;
    }
    Ok(())
}

pub fn restore_single_from(trash_root: &Path, trash_id: &str) -> Result<PathBuf, InteropError> {
    let trashed_path = trash_root.join("files").join(trash_id);
    let info_path = trash_root.join("info").join(format!("{trash_id}.trashinfo"));
    let info_contents = fs::read_to_string(&info_path)?;
    let (orig_str, _) = parse_trashinfo(&info_contents)
        .ok_or_else(|| InteropError::Parse(format!("invalid trashinfo: {}", info_path.display())))?;

    let orig_path = if Path::new(&orig_str).is_absolute() {
        PathBuf::from(&orig_str)
    } else if let Some(mount) = trash_root.parent() {
        mount.join(&orig_str)
    } else {
        PathBuf::from(&orig_str)
    };

    if let Some(parent) = orig_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let final_dest = resolve_restore_collision(&orig_path);
    if let Err(err) = fs::rename(&trashed_path, &final_dest) {
        if err.raw_os_error() == Some(18) {
            copy_recursive(&trashed_path, &final_dest)?;
            remove_any(&trashed_path)?;
        } else {
            return Err(err.into());
        }
    }
    let _ = fs::remove_file(&info_path);
    Ok(final_dest)
}

fn resolve_restore_collision(target: &Path) -> PathBuf {
    if !target.exists() && fs::symlink_metadata(target).is_err() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("/"));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".into());
    for i in 2..100_000 {
        let candidate = if let Some((stem, ext)) = name.rsplit_once('.')
            && !stem.is_empty()
        {
            parent.join(format!("{stem}.restored-{i}.{ext}"))
        } else {
            parent.join(format!("{name}.restored-{i}"))
        };
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    target.to_path_buf()
}

/// Empties all active trash directories.
pub fn empty_trash() -> Result<(), InteropError> {
    for root in all_trash_roots() {
        empty_trash_root(&root)?;
    }
    Ok(())
}

pub fn empty_trash_root(trash_root: &Path) -> Result<(), InteropError> {
    for sub in ["files", "info"] {
        let dir = trash_root.join(sub);
        if !dir.is_dir() {
            continue;
        }
        for item in fs::read_dir(&dir)? {
            let Ok(de) = item else { continue };
            remove_any(&de.path())?;
        }
    }
    Ok(())
}

fn copy_recursive(src: &Path, dst: &Path) -> Result<(), InteropError> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_dir() {
        fs::create_dir_all(dst)?;
        for item in fs::read_dir(src)? {
            let de = item?;
            copy_recursive(&de.path(), &dst.join(de.file_name()))?;
        }
        Ok(())
    } else if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
        Ok(())
    } else {
        fs::copy(src, dst)?;
        Ok(())
    }
}

fn remove_any(path: &Path) -> Result<(), InteropError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Virtual filesystem provider exposing `trash:///` natively through [`VfsProvider`].
#[derive(Clone, Default)]
pub struct TrashVfsProvider;

impl TrashVfsProvider {
    pub fn new() -> Self {
        Self
    }
}

impl VfsProvider for TrashVfsProvider {
    fn supports_scheme(&self, scheme: &str) -> bool {
        scheme == "trash"
    }

    fn read_dir(&self, _uri: &ScribaUri) -> DirStream {
        let (tx, rx) = async_channel::bounded(2);
        std::thread::Builder::new()
            .name("scriba-trash-readdir".into())
            .spawn(move || match list_trash_entries() {
                Ok(entries) => {
                    let _ = tx.send_blocking(Ok(entries));
                }
                Err(err) => {
                    let _ = tx.send_blocking(Err(VfsError::Io(err.to_string())));
                }
            })
            .ok();
        rx
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let entries = smol::unblock(list_trash_entries)
                .await
                .map_err(|e| VfsError::Io(e.to_string()))?;
            entries
                .into_iter()
                .find(|e| e.uri == uri)
                .ok_or_else(|| VfsError::NotFound(uri.to_string()))
        })
    }

    fn create_dir(&self, _uri: &ScribaUri, _recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async { Err(VfsError::PermissionDenied("cannot create folders in Trash".into())) })
    }

    fn create_file(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async { Err(VfsError::PermissionDenied("cannot create files in Trash".into())) })
    }

    fn rename(&self, _from: &ScribaUri, _to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async { Err(VfsError::PermissionDenied("cannot rename items in Trash".into())) })
    }

    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let Some(rest) = uri.as_str().strip_prefix("trash:///") else {
                    return Err(VfsError::InvalidUri(uri.to_string()));
                };
                let (root_ix, encoded_name) = match rest.split_once(':') {
                    Some((ix, name)) => (ix.parse::<usize>().unwrap_or(0), name),
                    None => (0, rest),
                };
                let roots = all_trash_roots();
                let root = roots
                    .get(root_ix)
                    .ok_or_else(|| VfsError::NotFound(uri.to_string()))?;
                let name = percent_decode_str(encoded_name)
                    .decode_utf8_lossy()
                    .into_owned();
                let file_path = root.join("files").join(&name);
                let info_path = root.join("info").join(format!("{name}.trashinfo"));
                if file_path.exists() || fs::symlink_metadata(&file_path).is_ok() {
                    remove_any(&file_path).map_err(|e| VfsError::Io(e.to_string()))?;
                }
                let _ = fs::remove_file(info_path);
                Ok(())
            })
            .await
        })
    }

    fn watch(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        let (_tx, rx) = async_channel::bounded(1);
        Box::pin(async move { Ok(rx) })
    }

    fn read_preview(
        &self,
        _uri: &ScribaUri,
        _max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>> {
        Box::pin(async { Err(VfsError::Other("preview not supported for trash items".into())) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_collision_list_restore_and_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let trash_root = tmp.path().join("Trash");
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();

        let f1 = work.join("note.txt");
        fs::write(&f1, b"first").unwrap();
        let id1 = trash_single_into(&f1, &trash_root, true).unwrap();
        assert_eq!(id1, "note.txt");
        assert!(!f1.exists());

        // Trash a second file with the same name -> collision suffix `.2.`
        fs::write(&f1, b"second").unwrap();
        let id2 = trash_single_into(&f1, &trash_root, true).unwrap();
        assert_eq!(id2, "note.2.txt");

        let mut listed = Vec::new();
        list_trash_entries_from(&trash_root, 0, &mut listed).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|e| e.trash_orig_path.is_some()));

        let restored = restore_single_from(&trash_root, &id1).unwrap();
        assert_eq!(fs::read_to_string(restored).unwrap(), "first");

        empty_trash_root(&trash_root).unwrap();
        let mut after_empty = Vec::new();
        list_trash_entries_from(&trash_root, 0, &mut after_empty).unwrap();
        assert!(after_empty.is_empty());
    }
}
