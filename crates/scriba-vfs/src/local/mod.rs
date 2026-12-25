pub mod watcher;

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use scriba_core::{
    BoxFuture, DirStats, DirStream, FileKind, GraphScanNode, GraphSnapshot, ScribaUri, VfsEntry,
    VfsError, VfsProvider, WatchStream, search_match_rank,
};

/// Size of the very first streamed directory batch for sub-10ms first paint.
const FIRST_BATCH_SIZE: usize = 256;
/// Size of subsequent streamed directory batches for high throughput on 50k+ dirs.
const NEXT_BATCH_SIZE: usize = 2_048;

const SEARCH_FIRST_BATCH: usize = 24;
const SEARCH_NEXT_BATCH: usize = 64;
const MAX_SEARCH_RESULTS: usize = 400;
const MAX_SEARCH_DIRS: usize = 30_000;
const MAX_SEARCH_DEPTH: usize = 8;
const SEARCH_FLUSH_INTERVAL: Duration = Duration::from_millis(35);

fn should_skip_search_dir(
    path: &Path,
    name: &str,
    include_hidden: bool,
    query_lower: &str,
) -> bool {
    if !include_hidden && name.starts_with('.') {
        return true;
    }
    if matches!(
        name,
        ".git"
            | "node_modules"
            | "__pycache__"
            | ".cache"
            | ".cargo"
            | ".rustup"
            | ".npm"
            | ".pnpm-store"
            | ".gradle"
            | ".m2"
            | "site-packages"
            | ".venv"
    ) && !query_lower.contains(&name.to_ascii_lowercase())
    {
        return true;
    }
    if name == "target"
        && !query_lower.contains("target")
        && path.parent().is_some_and(|p| p.join("Cargo.toml").exists())
    {
        return true;
    }
    false
}

fn user_dir_priority(name: &str) -> u8 {
    match name {
        "Desktop" | "Documents" | "Downloads" | "Pictures" | "Videos" | "Music" => 0,
        _ => 1,
    }
}

/// High-performance local `file://` provider using `std::fs` + Unix metadata.
///
/// Never pulls in GLib/GIO, making local browsing fast and responsive.
#[derive(Clone, Default)]
pub struct LocalFsProvider;

impl LocalFsProvider {
    pub fn new() -> Self {
        Self
    }
}

fn require_local_path(uri: &ScribaUri) -> Result<PathBuf, VfsError> {
    if !uri.is_local_file() {
        return Err(VfsError::UnsupportedScheme(uri.scheme().into()));
    }
    uri.to_local_path()
        .ok_or_else(|| VfsError::InvalidUri(uri.to_string()))
}

fn entry_from_path(path: &Path) -> Result<VfsEntry, VfsError> {
    let meta = fs::symlink_metadata(path)?;
    let ft = meta.file_type();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let is_hidden = name.starts_with('.') && name != "." && name != "..";

    let mut symlink_target = None;
    let kind = if ft.is_dir() {
        FileKind::Directory
    } else if ft.is_symlink() {
        symlink_target = fs::read_link(path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        match fs::metadata(path) {
            Ok(target_meta) => FileKind::Symlink {
                target_is_dir: target_meta.is_dir(),
                broken: false,
            },
            Err(_) => FileKind::Symlink {
                target_is_dir: false,
                broken: true,
            },
        }
    } else if ft.is_file() {
        FileKind::File
    } else if ft.is_block_device() {
        FileKind::BlockDevice
    } else if ft.is_char_device() {
        FileKind::CharDevice
    } else if ft.is_fifo() {
        FileKind::Fifo
    } else if ft.is_socket() {
        FileKind::Socket
    } else {
        FileKind::Other
    };

    let mode = meta.mode();
    let is_readable = (mode & 0o444) != 0;
    let is_writable = (mode & 0o222) != 0;

    Ok(VfsEntry {
        uri: ScribaUri::from_local_path(path),
        name,
        display_name: None,
        kind,
        size: if kind == FileKind::Directory {
            0
        } else {
            meta.len()
        },
        modified: meta.modified().ok(),
        accessed: meta.accessed().ok(),
        created: meta.created().ok(),
        mime_type: None,
        icon_name: None,
        is_hidden,
        is_readable,
        is_writable,
        unix_mode: Some(mode),
        symlink_target,
        trash_orig_path: None,
        trash_deleted_at: None,
    })
}

impl VfsProvider for LocalFsProvider {
    fn supports_scheme(&self, scheme: &str) -> bool {
        scheme == "file"
    }

    fn read_dir(&self, uri: &ScribaUri) -> DirStream {
        let (tx, rx) = async_channel::bounded(16);
        let path = match require_local_path(uri) {
            Ok(p) => p,
            Err(err) => {
                let _ = tx.try_send(Err(err));
                return rx;
            }
        };

        let tx_err = tx.clone();
        let spawn_res = std::thread::Builder::new()
            .name("scriba-local-readdir".into())
            .spawn(move || {
                let read_dir = match fs::read_dir(&path) {
                    Ok(rd) => rd,
                    Err(err) => {
                        let _ = tx.send_blocking(Err(VfsError::from(err)));
                        return;
                    }
                };

                let mut target_batch = FIRST_BATCH_SIZE;
                let mut batch = Vec::with_capacity(FIRST_BATCH_SIZE);

                for item in read_dir {
                    if tx.is_closed() {
                        return;
                    }
                    let dir_entry = match item {
                        Ok(de) => de,
                        Err(err) => {
                            tracing::debug!(error = %err, "skipping unreadable dir entry");
                            continue;
                        }
                    };
                    let entry_path = dir_entry.path();
                    match entry_from_path(&entry_path) {
                        Ok(entry) => batch.push(entry),
                        Err(err) => {
                            tracing::debug!(
                                error = %err,
                                path = %entry_path.display(),
                                "skipping entry with unreadable metadata"
                            );
                        }
                    }
                    if batch.len() >= target_batch {
                        let to_send =
                            std::mem::replace(&mut batch, Vec::with_capacity(NEXT_BATCH_SIZE));
                        if tx.send_blocking(Ok(to_send)).is_err() {
                            return;
                        }
                        target_batch = NEXT_BATCH_SIZE;
                    }
                }

                if !batch.is_empty() && !tx.is_closed() {
                    let _ = tx.send_blocking(Ok(batch));
                }
            });

        if let Err(err) = spawn_res {
            let _ = tx_err.try_send(Err(VfsError::Io(format!(
                "failed to spawn readdir thread: {err}"
            ))));
        }

        rx
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || entry_from_path(&path)).await
        })
    }

    fn create_dir(&self, uri: &ScribaUri, recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || {
                if recursive {
                    fs::create_dir_all(&path)?;
                } else {
                    fs::create_dir(&path)?;
                }
                Ok(())
            })
            .await
        })
    }

    fn create_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || {
                File::create_new(&path)?;
                Ok(())
            })
            .await
        })
    }

    fn rename(&self, from: &ScribaUri, to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let from = from.clone();
        let to = to.clone();
        Box::pin(async move {
            let from_path = require_local_path(&from)?;
            let to_path = require_local_path(&to)?;
            smol::unblock(move || {
                fs::rename(&from_path, &to_path)?;
                Ok(())
            })
            .await
        })
    }

    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || {
                let meta = fs::symlink_metadata(&path)?;
                if meta.file_type().is_dir() {
                    fs::remove_dir_all(&path)?;
                } else {
                    fs::remove_file(&path)?;
                }
                Ok(())
            })
            .await
        })
    }

    fn watch(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || watcher::watch_local_dir(path)).await
        })
    }

    fn read_preview(
        &self,
        uri: &ScribaUri,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || {
                let file = File::open(&path)?;
                let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
                file.take(max_bytes as u64).read_to_end(&mut buf)?;
                Ok(buf)
            })
            .await
        })
    }

    fn search_recursive(
        &self,
        root_uri: &ScribaUri,
        query: &str,
        show_hidden: bool,
    ) -> DirStream {
        let (tx, rx) = async_channel::bounded(16);
        let query_lower = query.trim().to_lowercase();
        if query_lower.is_empty() {
            return rx;
        }
        let Ok(root_path) = require_local_path(root_uri) else {
            return rx;
        };

        let _ = std::thread::Builder::new()
            .name("scriba-local-search".into())
            .spawn(move || {
                let tokens: Vec<&str> = query_lower.split_whitespace().collect();
                if tokens.is_empty() {
                    return;
                }
                let include_hidden = show_hidden || query_lower.starts_with('.');

                let Ok(root_rd) = fs::read_dir(&root_path) else {
                    return;
                };
                let mut first_level: Vec<(u8, String, PathBuf)> = Vec::new();
                for item in root_rd.flatten() {
                    if tx.is_closed() {
                        return;
                    }
                    let name = item.file_name().to_string_lossy().into_owned();
                    let Ok(ft) = item.file_type() else {
                        continue;
                    };
                    if !ft.is_dir() {
                        continue;
                    }
                    let entry_path = item.path();
                    if should_skip_search_dir(&entry_path, &name, include_hidden, &query_lower) {
                        continue;
                    }
                    first_level.push((user_dir_priority(&name), name, entry_path));
                }
                first_level.sort_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
                });

                let mut queue: VecDeque<(PathBuf, usize)> = first_level
                    .into_iter()
                    .map(|(_, _, p)| (p, 1))
                    .collect();

                let mut batch = Vec::with_capacity(SEARCH_FIRST_BATCH);
                let mut target_batch = SEARCH_FIRST_BATCH;
                let mut sent = 0usize;
                let mut dirs_visited = 0usize;
                let mut last_flush = Instant::now();

                while let Some((dir, depth)) = queue.pop_front() {
                    if tx.is_closed() || sent >= MAX_SEARCH_RESULTS || dirs_visited >= MAX_SEARCH_DIRS
                    {
                        break;
                    }
                    dirs_visited += 1;
                    let Ok(rd) = fs::read_dir(&dir) else {
                        continue;
                    };
                    for item in rd.flatten() {
                        if tx.is_closed() || sent >= MAX_SEARCH_RESULTS {
                            break;
                        }
                        let name = item.file_name().to_string_lossy().into_owned();
                        if !include_hidden && name.starts_with('.') {
                            continue;
                        }
                        let Ok(ft) = item.file_type() else {
                            continue;
                        };
                        let entry_path = item.path();
                        if search_match_rank(&name, &query_lower, &tokens).is_some()
                            && let Ok(entry) = entry_from_path(&entry_path)
                        {
                            batch.push(entry);
                            sent += 1;
                            if batch.len() >= target_batch
                                || last_flush.elapsed() >= SEARCH_FLUSH_INTERVAL
                            {
                                let flush = std::mem::replace(
                                    &mut batch,
                                    Vec::with_capacity(SEARCH_NEXT_BATCH),
                                );
                                if tx.send_blocking(Ok(flush)).is_err() {
                                    return;
                                }
                                target_batch = SEARCH_NEXT_BATCH;
                                last_flush = Instant::now();
                            }
                        }
                        if ft.is_dir()
                            && depth < MAX_SEARCH_DEPTH
                            && !should_skip_search_dir(&entry_path, &name, include_hidden, &query_lower)
                        {
                            queue.push_back((entry_path, depth + 1));
                        }
                    }
                }

                if !batch.is_empty() && !tx.is_closed() {
                    let _ = tx.send_blocking(Ok(batch));
                }
            });

        rx
    }

    fn scan_graph(
        &self,
        root_uri: &ScribaUri,
        max_depth: usize,
        max_nodes: usize,
        show_hidden: bool,
        include_files: bool,
    ) -> BoxFuture<'_, Result<Option<GraphSnapshot>, VfsError>> {
        let root_uri = root_uri.clone();
        Box::pin(async move {
            let root_path = require_local_path(&root_uri)?;
            let max_depth = max_depth.clamp(1, 4);
            let max_nodes = max_nodes.clamp(16, 400);
            smol::unblock(move || {
                let root_entry = entry_from_path(&root_path).unwrap_or_else(|_| {
                    let name = root_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".into());
                    VfsEntry {
                        uri: root_uri.clone(),
                        name,
                        display_name: None,
                        kind: FileKind::Directory,
                        size: 0,
                        modified: None,
                        accessed: None,
                        created: None,
                        mime_type: None,
                        icon_name: None,
                        is_hidden: false,
                        is_readable: true,
                        is_writable: false,
                        unix_mode: None,
                        symlink_target: None,
                        trash_orig_path: None,
                        trash_deleted_at: None,
                    }
                });

                let mut nodes = vec![GraphScanNode {
                    entry: root_entry,
                    depth: 0,
                    parent_idx: None,
                    truncated_children: false,
                }];
                let mut queue = VecDeque::new();
                queue.push_back((0usize, root_path));
                let mut truncated = false;

                while let Some((parent_idx, dir_path)) = queue.pop_front() {
                    let parent_depth = nodes[parent_idx].depth;
                    if parent_depth >= max_depth {
                        continue;
                    }
                    if nodes.len() >= max_nodes {
                        truncated = true;
                        break;
                    }
                    if parent_depth >= 1 {
                        let dir_name = nodes[parent_idx].entry.name.as_str();
                        if should_skip_search_dir(&dir_path, dir_name, show_hidden, "") {
                            nodes[parent_idx].truncated_children = true;
                            continue;
                        }
                    }

                    let Ok(rd) = fs::read_dir(&dir_path) else {
                        continue;
                    };
                    let mut children: Vec<VfsEntry> = Vec::new();
                    for item in rd.flatten() {
                        let Ok(entry) = entry_from_path(&item.path()) else {
                            continue;
                        };
                        if !show_hidden && entry.is_hidden {
                            continue;
                        }
                        if !include_files && !entry.is_dir_like() {
                            continue;
                        }
                        children.push(entry);
                    }

                    children.sort_by(|a, b| {
                        b.is_dir_like()
                            .cmp(&a.is_dir_like())
                            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
                    });

                    let child_cap = if parent_depth == 0 { 96 } else { 24 };
                    if children.len() > child_cap {
                        nodes[parent_idx].truncated_children = true;
                        truncated = true;
                    }

                    for child in children.into_iter().take(child_cap) {
                        if nodes.len() >= max_nodes {
                            nodes[parent_idx].truncated_children = true;
                            truncated = true;
                            break;
                        }
                        let is_dir = child.is_dir_like();
                        let child_path = child.uri.to_local_path();
                        let child_idx = nodes.len();
                        nodes.push(GraphScanNode {
                            entry: child,
                            depth: parent_depth + 1,
                            parent_idx: Some(parent_idx),
                            truncated_children: false,
                        });
                        if is_dir
                            && parent_depth + 1 < max_depth
                            && let Some(p) = child_path
                        {
                            queue.push_back((child_idx, p));
                        }
                    }
                }

                Ok(Some(GraphSnapshot {
                    root_uri,
                    nodes,
                    truncated,
                }))
            })
            .await
        })
    }

    fn set_permissions(
        &self,
        uri: &ScribaUri,
        unix_mode: u32,
    ) -> BoxFuture<'_, Result<(), VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let path = require_local_path(&uri)?;
            smol::unblock(move || {
                let perms = fs::Permissions::from_mode(unix_mode & 0o7777);
                fs::set_permissions(&path, perms)?;
                Ok(())
            })
            .await
        })
    }

    fn dir_stats(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<DirStats, VfsError>> {
        let uri = uri.clone();
        Box::pin(async move {
            let root = require_local_path(&uri)?;
            smol::unblock(move || {
                const MAX_ENTRIES: usize = 250_000;
                let mut stats = DirStats::default();
                let root_meta = fs::symlink_metadata(&root)?;
                if !root_meta.file_type().is_dir() {
                    stats.total_bytes = root_meta.len();
                    stats.file_count = 1;
                    return Ok(stats);
                }
                let mut queue = VecDeque::new();
                queue.push_back(root);
                let mut seen = 0usize;
                while let Some(dir) = queue.pop_front() {
                    let Ok(rd) = fs::read_dir(&dir) else {
                        continue;
                    };
                    for item in rd.flatten() {
                        if seen >= MAX_ENTRIES {
                            stats.truncated = true;
                            return Ok(stats);
                        }
                        seen += 1;
                        let p = item.path();
                        let Ok(meta) = fs::symlink_metadata(&p) else {
                            continue;
                        };
                        let ft = meta.file_type();
                        if ft.is_dir() {
                            stats.dir_count += 1;
                            queue.push_back(p);
                        } else {
                            stats.file_count += 1;
                            stats.total_bytes = stats.total_bytes.saturating_add(meta.len());
                        }
                    }
                }
                Ok(stats)
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};

    use scriba_core::{FilterSpec, SortSpec, compute_visible_indices};
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn local_read_dir_and_crud() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let root = ScribaUri::from_local_path(tmp.path());
            let provider = LocalFsProvider::new();

            let dir_uri = root.join("folder");
            let file_uri = root.join("hello.txt");
            let hidden_uri = root.join(".hidden");
            provider.create_dir(&dir_uri, false).await.unwrap();
            provider.create_file(&file_uri).await.unwrap();
            provider.create_file(&hidden_uri).await.unwrap();

            symlink(dir_uri.to_local_path().unwrap(), tmp.path().join("link_dir")).unwrap();
            symlink(tmp.path().join("missing"), tmp.path().join("broken_link")).unwrap();

            let rx = provider.read_dir(&root);
            let mut entries = Vec::new();
            while let Ok(batch) = rx.recv().await {
                entries.extend(batch.unwrap());
            }
            assert_eq!(entries.len(), 5);

            let hidden = entries.iter().find(|e| e.name == ".hidden").unwrap();
            assert!(hidden.is_hidden);

            let link_dir = entries.iter().find(|e| e.name == "link_dir").unwrap();
            assert_eq!(
                link_dir.kind,
                FileKind::Symlink {
                    target_is_dir: true,
                    broken: false
                }
            );

            let broken = entries.iter().find(|e| e.name == "broken_link").unwrap();
            assert_eq!(
                broken.kind,
                FileKind::Symlink {
                    target_is_dir: false,
                    broken: true
                }
            );

            let renamed_uri = root.join("renamed.txt");
            provider.rename(&file_uri, &renamed_uri).await.unwrap();
            assert_eq!(provider.stat(&renamed_uri).await.unwrap().name, "renamed.txt");

            provider.delete_permanent(&renamed_uri).await.unwrap();
            assert!(provider.stat(&renamed_uri).await.is_err());
        });
    }

    #[test]
    fn local_watcher_emits_events() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let root = ScribaUri::from_local_path(tmp.path());
            let provider = LocalFsProvider::new();

            let watch_rx = provider.watch(&root).await.unwrap();
            fs::write(tmp.path().join("new_file.txt"), b"hello").unwrap();

            let event = smol::future::or(
                async { watch_rx.recv().await.ok() },
                async {
                    smol::Timer::after(Duration::from_secs(3)).await;
                    None
                },
            )
            .await;
            assert!(event.is_some(), "expected DirChangeEvent from inotify");
        });
    }

    #[test]
    #[ignore = "creates 50,000 temp files for performance benchmarking"]
    fn bench_50k_dir() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let create_start = Instant::now();
            for i in 0..50_000 {
                let p = tmp.path().join(format!("entry_{i:05}.txt"));
                File::create(&p).unwrap();
            }
            println!(
                "Created 50,000 files in {:.1} ms",
                create_start.elapsed().as_secs_f64() * 1000.0
            );

            let provider = LocalFsProvider::new();
            let root = ScribaUri::from_local_path(tmp.path());
            let enum_start = Instant::now();
            let rx = provider.read_dir(&root);

            let mut entries = Vec::with_capacity(50_000);
            let mut first_batch_ms = None;
            while let Ok(batch) = rx.recv().await {
                let batch = batch.unwrap();
                if first_batch_ms.is_none() {
                    first_batch_ms = Some(enum_start.elapsed().as_secs_f64() * 1000.0);
                }
                entries.extend(batch);
            }
            let total_enum_ms = enum_start.elapsed().as_secs_f64() * 1000.0;

            let sort_start = Instant::now();
            let visible = compute_visible_indices(
                &entries,
                &SortSpec::default(),
                &FilterSpec::default(),
            );
            let sort_ms = sort_start.elapsed().as_secs_f64() * 1000.0;

            println!(
                "First batch (256): {:.2} ms | Full enum (50k): {:.1} ms | Sort (50k): {:.2} ms",
                first_batch_ms.unwrap_or(-1.0),
                total_enum_ms,
                sort_ms
            );
            assert_eq!(entries.len(), 50_000);
            assert_eq!(visible.len(), 50_000);
        });
    }

    #[test]
    fn local_search_recursive_finds_nested_entries_and_skips_noise() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let root = tmp.path();
            fs::write(root.join("project_root.txt"), b"root").unwrap();
            fs::create_dir_all(root.join("docs/sub")).unwrap();
            fs::write(root.join("docs/provocare.pdf"), b"pdf").unwrap();
            fs::write(root.join("docs/sub/Proiect.txt"), b"nested").unwrap();
            fs::create_dir_all(root.join(".hidden")).unwrap();
            fs::write(root.join(".hidden/pro_secret.txt"), b"secret").unwrap();
            fs::create_dir_all(root.join("node_modules/pro_pkg")).unwrap();
            fs::write(root.join("node_modules/pro_pkg/index.js"), b"js").unwrap();

            let provider = LocalFsProvider::new();
            let root_uri = ScribaUri::from_local_path(root);

            let rx = provider.search_recursive(&root_uri, "pro", false);
            let mut found = Vec::new();
            while let Ok(batch) = rx.recv().await {
                found.extend(batch.unwrap());
            }
            let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
            assert!(!names.contains(&"project_root.txt"));
            assert!(names.contains(&"provocare.pdf"));
            assert!(names.contains(&"Proiect.txt"));
            assert!(!names.contains(&"pro_secret.txt"));
            assert!(!names.contains(&"index.js"));
            assert!(!names.contains(&"pro_pkg"));

            let rx_hidden = provider.search_recursive(&root_uri, "pro", true);
            let mut found_hidden = Vec::new();
            while let Ok(batch) = rx_hidden.recv().await {
                found_hidden.extend(batch.unwrap());
            }
            let hidden_names: Vec<&str> = found_hidden.iter().map(|e| e.name.as_str()).collect();
            assert!(hidden_names.contains(&"pro_secret.txt"));
            assert!(!hidden_names.contains(&"pro_pkg"));
        });
    }

    #[test]
    fn local_scan_graph_respects_depth_caps_and_folders_only() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let root = tmp.path();
            fs::create_dir_all(root.join("alpha/sub")).unwrap();
            fs::write(root.join("root.txt"), b"r").unwrap();
            fs::write(root.join("alpha/nested.txt"), b"n").unwrap();
            fs::write(root.join("alpha/sub/deep.txt"), b"d").unwrap();
            fs::write(root.join(".secret"), b"s").unwrap();
            fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
            fs::write(root.join("node_modules/pkg/index.js"), b"j").unwrap();

            let provider = LocalFsProvider::new();
            let root_uri = ScribaUri::from_local_path(root);

            // Depth 1 without hidden
            let snap1 = provider
                .scan_graph(&root_uri, 1, 100, false, true)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(snap1.nodes[0].depth, 0);
            assert!(snap1.nodes[0].parent_idx.is_none());
            let names1: Vec<&str> = snap1.nodes.iter().map(|n| n.entry.name.as_str()).collect();
            assert!(names1.contains(&"alpha"));
            assert!(names1.contains(&"root.txt"));
            assert!(!names1.contains(&"nested.txt"));
            assert!(!names1.contains(&".secret"));

            // Depth 2 with files: finds nested.txt & sub, skips deep.txt & node_modules expansion
            let snap2 = provider
                .scan_graph(&root_uri, 2, 100, false, true)
                .await
                .unwrap()
                .unwrap();
            let names2: Vec<&str> = snap2.nodes.iter().map(|n| n.entry.name.as_str()).collect();
            assert!(names2.contains(&"alpha"));
            assert!(names2.contains(&"sub"));
            assert!(names2.contains(&"nested.txt"));
            assert!(!names2.contains(&"deep.txt"));
            assert!(!names2.contains(&"pkg"));
            let nm_node = snap2
                .nodes
                .iter()
                .find(|n| n.entry.name == "node_modules")
                .unwrap();
            assert!(nm_node.truncated_children);
            for (idx, node) in snap2.nodes.iter().enumerate() {
                if let Some(p) = node.parent_idx {
                    assert!(p < idx);
                    assert_eq!(snap2.nodes[p].depth + 1, node.depth);
                }
            }

            // Folders only + show hidden
            let snap_dirs = provider
                .scan_graph(&root_uri, 2, 100, true, false)
                .await
                .unwrap()
                .unwrap();
            assert!(snap_dirs.nodes.iter().all(|n| n.entry.is_dir_like()));
            assert!(!snap_dirs.nodes.iter().any(|n| n.entry.name == "root.txt"));
        });
    }

    #[test]
    fn local_set_permissions_and_dir_stats() {
        smol::block_on(async {
            let tmp = TempDir::new().unwrap();
            let sub = tmp.path().join("sub");
            fs::create_dir_all(&sub).unwrap();
            let f1 = tmp.path().join("script.sh");
            let f2 = sub.join("data.bin");
            fs::write(&f1, b"#!/bin/sh\n").unwrap();
            fs::write(&f2, vec![0u8; 42]).unwrap();

            let provider = LocalFsProvider::new();
            let f1_uri = ScribaUri::from_local_path(&f1);
            provider.set_permissions(&f1_uri, 0o755).await.unwrap();
            let meta = fs::symlink_metadata(&f1).unwrap();
            assert_eq!(meta.mode() & 0o777, 0o755);

            let stats = provider
                .dir_stats(&ScribaUri::from_local_path(tmp.path()))
                .await
                .unwrap();
            assert_eq!(stats.dir_count, 1);
            assert_eq!(stats.file_count, 2);
            assert_eq!(stats.total_bytes, 10 + 42);
            assert!(!stats.truncated);
        });
    }
}
