pub mod watcher;

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use scriba_core::{
    BoxFuture, DirStream, FileKind, ScribaUri, VfsEntry, VfsError, VfsProvider, WatchStream,
};

/// Size of the very first streamed directory batch for sub-10ms first paint.
const FIRST_BATCH_SIZE: usize = 256;
/// Size of subsequent streamed directory batches for high throughput on 50k+ dirs.
const NEXT_BATCH_SIZE: usize = 2_048;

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
}
