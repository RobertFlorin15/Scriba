use std::path::PathBuf;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode, CreateKind, EventKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use scriba_core::{DirChangeEvent, ScribaUri, VfsError, WatchStream};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(60);

/// Starts a non-recursive `inotify` watcher on a local directory.
///
/// Uses trailing-edge debouncing so burst writes coalesce into a single refresh
/// without dropping the final state change, and exits automatically when the
/// returned [`WatchStream`] receiver is dropped.
pub fn watch_local_dir(path: PathBuf) -> Result<WatchStream, VfsError> {
    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let config = Config::default().with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE);
    let mut watcher = RecommendedWatcher::new(
        move |res| {
            let _ = raw_tx.send(res);
        },
        config,
    )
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
            let mut pending: Option<(DirChangeEvent, Instant)> = None;

            loop {
                if out_tx.is_closed() {
                    break;
                }

                let timeout = match pending {
                    Some((_, first_at)) => DEBOUNCE_WINDOW.saturating_sub(first_at.elapsed()),
                    None => Duration::from_millis(250),
                };

                match raw_rx.recv_timeout(timeout) {
                    Ok(Ok(event)) => {
                        if let Some(mapped) = map_notify_event(&dir_uri, event) {
                            coalesce_pending(&mut pending, &dir_uri, mapped, Instant::now());
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(error = %err, path = %dir_uri, "inotify watcher error");
                        coalesce_pending(
                            &mut pending,
                            &dir_uri,
                            DirChangeEvent::NeedsFullReload(dir_uri.clone()),
                            Instant::now(),
                        );
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if let Some((ev, _)) = pending.take()
                            && matches!(out_tx.try_send(ev), Err(async_channel::TrySendError::Closed(_)))
                        {
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        if let Some((ev, _)) = pending.take() {
                            let _ = out_tx.try_send(ev);
                        }
                        break;
                    }
                }
            }
        })
        .map_err(|e| VfsError::Io(format!("failed to spawn watcher thread: {e}")))?;

    Ok(out_rx)
}

fn coalesce_pending(
    pending: &mut Option<(DirChangeEvent, Instant)>,
    dir_uri: &ScribaUri,
    incoming: DirChangeEvent,
    now: Instant,
) {
    match pending {
        None => *pending = Some((incoming, now)),
        Some((existing, _)) => {
            *existing = DirChangeEvent::NeedsFullReload(dir_uri.clone());
        }
    }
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
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if event.paths.len() >= 2 => {
            Some(DirChangeEvent::Renamed {
                from: ScribaUri::from_local_path(&event.paths[0]),
                to: ScribaUri::from_local_path(&event.paths[1]),
            })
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
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => {
            first_uri.map(DirChangeEvent::Modified)
        }
        EventKind::Any | EventKind::Other => Some(DirChangeEvent::NeedsFullReload(dir_uri.clone())),
        EventKind::Access(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_edge_coalesce_preserves_single_event_and_merges_burst() {
        let dir = ScribaUri::parse("file:///tmp/watch").unwrap();
        let a = ScribaUri::parse("file:///tmp/watch/a.txt").unwrap();
        let b = ScribaUri::parse("file:///tmp/watch/b.txt").unwrap();
        let mut pending = None;
        let t0 = Instant::now();

        coalesce_pending(&mut pending, &dir, DirChangeEvent::Created(a.clone()), t0);
        assert_eq!(pending.as_ref().unwrap().0, DirChangeEvent::Created(a));

        coalesce_pending(
            &mut pending,
            &dir,
            DirChangeEvent::Modified(b),
            t0 + Duration::from_millis(5),
        );
        assert_eq!(
            pending.as_ref().unwrap().0,
            DirChangeEvent::NeedsFullReload(dir)
        );
        assert_eq!(pending.as_ref().unwrap().1, t0);
    }

    #[test]
    fn maps_close_write_and_ignores_open() {
        let dir = ScribaUri::parse("file:///tmp/watch").unwrap();
        let file = PathBuf::from("/tmp/watch/doc.txt");

        let close_write = notify::Event::new(EventKind::Access(AccessKind::Close(
            AccessMode::Write,
        )))
        .add_path(file.clone());
        assert_eq!(
            map_notify_event(&dir, close_write),
            Some(DirChangeEvent::Modified(
                ScribaUri::from_local_path(&file)
            ))
        );

        let open = notify::Event::new(EventKind::Access(AccessKind::Open(AccessMode::Read)))
            .add_path(file);
        assert_eq!(map_notify_event(&dir, open), None);
    }
}
