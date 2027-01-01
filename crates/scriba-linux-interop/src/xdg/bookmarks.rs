use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use percent_encoding::percent_decode_str;
use scriba_core::{Bookmark, InteropError, ScribaUri};

static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

/// Returns the standard GTK 3/4 bookmarks file path (`~/.config/gtk-3.0/bookmarks`).
pub fn bookmarks_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    config_dir.join("gtk-3.0").join("bookmarks")
}

/// Reads bookmarks from `~/.config/gtk-3.0/bookmarks`.
pub fn read_bookmarks() -> Result<Vec<Bookmark>, InteropError> {
    let path = bookmarks_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let contents = fs::read_to_string(path)?;
    Ok(parse_bookmarks(&contents))
}

/// Parses GTK bookmarks file contents (`<uri>` or `<uri> <label>` per line).
pub fn parse_bookmarks(contents: &str) -> Vec<Bookmark> {
    let mut bookmarks = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (raw_uri, custom_label) = match line.split_once(char::is_whitespace) {
            Some((u, l)) => (u.trim(), Some(l.trim())),
            None => (line, None),
        };
        let Ok(uri) = ScribaUri::parse(raw_uri) else {
            continue;
        };
        let label = custom_label
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| uri.file_name())
            .unwrap_or_else(|| {
                percent_decode_str(raw_uri)
                    .decode_utf8_lossy()
                    .into_owned()
            });
        bookmarks.push(Bookmark { uri, label });
    }
    bookmarks
}

/// Serializes bookmarks in GTK `bookmarks` file format.
pub fn format_bookmarks(bookmarks: &[Bookmark]) -> String {
    let mut out = String::new();
    for bm in bookmarks {
        let clean_label: String = bm
            .label
            .chars()
            .filter(|c| *c != '\r' && *c != '\n')
            .collect();
        let clean_label = clean_label.trim();
        let default_label = bm.uri.file_name();
        if default_label.as_deref() == Some(clean_label) || clean_label.is_empty() {
            out.push_str(bm.uri.as_str());
        } else {
            out.push_str(bm.uri.as_str());
            out.push(' ');
            out.push_str(clean_label);
        }
        out.push('\n');
    }
    out
}

/// Atomically persists bookmarks to `~/.config/gtk-3.0/bookmarks`.
pub fn save_bookmarks(bookmarks: &[Bookmark]) -> Result<(), InteropError> {
    let path = bookmarks_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(
        "bookmarks.scriba.{}.{}.tmp",
        std::process::id(),
        tmp_id
    ));
    let res = fs::write(&tmp_path, format_bookmarks(bookmarks))
        .and_then(|()| fs::rename(&tmp_path, &path));
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

/// Returns true only for filesystem events that can actually modify the `bookmarks` file.
///
/// Crucially ignores `EventKind::Access` (`IN_OPEN`) so reading `bookmarks` inside the
/// watcher never triggers an infinite reload loop.
pub(crate) fn is_bookmarks_change_event(event: &Event) -> bool {
    let is_mutation = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    );
    is_mutation
        && event
            .paths
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n == "bookmarks"))
}

/// Watches `~/.config/gtk-3.0/` and streams updated bookmark lists whenever the file changes.
pub fn watch_bookmarks() -> async_channel::Receiver<Vec<Bookmark>> {
    let (tx, rx) = async_channel::bounded(8);
    let path = bookmarks_path();
    let Some(watch_dir) = path.parent().map(PathBuf::from) else {
        return rx;
    };
    if !watch_dir.exists() {
        let _ = fs::create_dir_all(&watch_dir);
    }
    if !watch_dir.exists() {
        return rx;
    }

    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let config = Config::default().with_event_kinds(EventKindMask::CORE);
    let Ok(mut watcher) = RecommendedWatcher::new(
        move |res| {
            let _ = raw_tx.send(res);
        },
        config,
    ) else {
        return rx;
    };
    if watcher
        .watch(&watch_dir, RecursiveMode::NonRecursive)
        .is_err()
    {
        return rx;
    }

    let _ = std::thread::Builder::new()
        .name("scriba-bookmarks-watch".into())
        .spawn(move || {
            let _watcher = watcher;
            let mut last_sent = read_bookmarks().ok();
            loop {
                if tx.is_closed() {
                    break;
                }
                match raw_rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Ok(event)) => {
                        if is_bookmarks_change_event(&event)
                            && let Ok(updated) = read_bookmarks()
                            && last_sent.as_ref() != Some(&updated)
                        {
                            last_sent = Some(updated.clone());
                            if tx.send_blocking(updated).is_err() {
                                break;
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::debug!(error = %err, "bookmarks watcher error");
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, ModifyKind, RemoveKind};

    #[test]
    fn parse_and_format_bookmarks_round_trip() {
        let raw = "\
file:///home/robert/Projects
file:///home/robert/My%20Work Work Stuff
sftp://dev.local/srv/app Remote App
";
        let parsed = parse_bookmarks(raw);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].label, "Projects");
        assert_eq!(parsed[1].uri.display_path(), "/home/robert/My Work");
        assert_eq!(parsed[1].label, "Work Stuff");
        assert_eq!(parsed[2].uri.scheme(), "sftp");
        assert_eq!(parsed[2].label, "Remote App");

        let serialized = format_bookmarks(&parsed);
        assert_eq!(serialized, raw);
    }

    #[test]
    fn format_bookmarks_strips_newlines_from_labels() {
        let bms = vec![Bookmark {
            uri: ScribaUri::parse("file:///home/robert/Docs").unwrap(),
            label: "Line1\r\nLine2".into(),
        }];
        let serialized = format_bookmarks(&bms);
        assert_eq!(serialized, "file:///home/robert/Docs Line1Line2\n");
    }

    #[test]
    fn watcher_ignores_access_events_and_accepts_mutations() {
        let bm_path = PathBuf::from("/tmp/gtk-3.0/bookmarks");
        let other_path = PathBuf::from("/tmp/gtk-3.0/settings.ini");

        let open_ev = Event::new(EventKind::Access(AccessKind::Open(
            notify::event::AccessMode::Read,
        )))
        .add_path(bm_path.clone());
        assert!(!is_bookmarks_change_event(&open_ev));

        let modify_ev = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(bm_path.clone());
        assert!(is_bookmarks_change_event(&modify_ev));

        let create_ev =
            Event::new(EventKind::Create(CreateKind::File)).add_path(bm_path.clone());
        assert!(is_bookmarks_change_event(&create_ev));

        let remove_ev = Event::new(EventKind::Remove(RemoveKind::File)).add_path(bm_path);
        assert!(is_bookmarks_change_event(&remove_ev));

        let unrelated_ev = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(other_path);
        assert!(!is_bookmarks_change_event(&unrelated_ev));
    }
}
