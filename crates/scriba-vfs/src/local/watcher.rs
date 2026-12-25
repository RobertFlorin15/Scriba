use std::path::PathBuf;
use std::time::{Duration, Instant};

use notify::event::{CreateKind, EventKind, ModifyKind, RemoveKind};
use notify::{RecursiveMode, Watcher, recommended_watcher};
use scriba_core::{DirChangeEvent, ScribaUri, VfsError, WatchStream};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(60);

/// Starts a non-recursive `inotify` watcher on a local directory.
///
/// The watcher thread exits automatically when the returned [`WatchStream`]
/// receiver is dropped by the UI (e.g., on navigation or tab close).
pub fn watch_local_dir(path: PathBuf) -> Result<WatchStream, VfsError> {
    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let mut watcher = recommended_watcher(move |res| {
        let _ = raw_tx.send(res);
    })
    .map_err(|e| VfsError::Io(format!("failed to create watcher: {e}")))?;

    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| VfsError::Io(format!("failed to watch {}: {e}", path.display())))?;

    let (out_tx, out_rx) = async_channel::bounded(64);
    let dir_uri = ScribaUri::from_local_path(&path);

    std::thread::Builder::new()
        .name("scriba-inotify-watcher".into())
        .spawn(move || {
            let _watcher = watcher;
            let mut last_emit = Instant::now() - DEBOUNCE_WINDOW;

            loop {
                if out_tx.is_closed() {
                    break;
                }

                match raw_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Ok(event)) => {
                        if let Some(mapped) = map_notify_event(&dir_uri, event) {
                            let now = Instant::now();
                            // Coalesce rapid bursts into a single refresh signal while
                            // preserving discrete events when quiet.
                            let event_to_send = if now.duration_since(last_emit) < DEBOUNCE_WINDOW {
                                continue;
                            } else {
                                last_emit = now;
                                mapped
                            };
                            if out_tx.send_blocking(event_to_send).is_err() {
                                break;
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(error = %err, path = %dir_uri, "inotify watcher error");
                        if out_tx
                            .send_blocking(DirChangeEvent::NeedsFullReload(dir_uri.clone()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| VfsError::Io(format!("failed to spawn watcher thread: {e}")))?;

    Ok(out_rx)
}

fn map_notify_event(dir_uri: &ScribaUri, event: notify::Event) -> Option<DirChangeEvent> {
    let first_uri = event
        .paths
        .first()
        .map(|p| ScribaUri::from_local_path(p));

    match event.kind {
        EventKind::Create(CreateKind::Any | CreateKind::File | CreateKind::Folder | CreateKind::Other) => {
            first_uri.map(DirChangeEvent::Created)
        }
        EventKind::Remove(RemoveKind::Any | RemoveKind::File | RemoveKind::Folder | RemoveKind::Other) => {
            first_uri.map(DirChangeEvent::Deleted)
        }
        EventKind::Modify(ModifyKind::Name(_)) => {
            if event.paths.len() >= 2 {
                Some(DirChangeEvent::Renamed {
                    from: ScribaUri::from_local_path(&event.paths[0]),
                    to: ScribaUri::from_local_path(&event.paths[1]),
                })
            } else {
                Some(DirChangeEvent::NeedsFullReload(dir_uri.clone()))
            }
        }
        EventKind::Modify(
            ModifyKind::Data(_) | ModifyKind::Metadata(_) | ModifyKind::Any | ModifyKind::Other,
        ) => first_uri.map(DirChangeEvent::Modified),
        EventKind::Any | EventKind::Other => Some(DirChangeEvent::NeedsFullReload(dir_uri.clone())),
        EventKind::Access(_) => None,
    }
}
