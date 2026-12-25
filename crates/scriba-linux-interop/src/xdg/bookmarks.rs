use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use notify::{RecursiveMode, Watcher, recommended_watcher};
use percent_encoding::percent_decode_str;
use scriba_core::{Bookmark, InteropError, ScribaUri};

/// Returns the standard GTK 3/4 bookmarks file path (`~/.config/gtk-3.0/bookmarks`).
pub fn bookmarks_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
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
        let default_label = bm.uri.file_name();
        if default_label.as_deref() == Some(bm.label.as_str()) || bm.label.trim().is_empty() {
            out.push_str(bm.uri.as_str());
        } else {
            out.push_str(bm.uri.as_str());
            out.push(' ');
            out.push_str(bm.label.trim());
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
    let tmp_path = path.with_extension("bookmarks.scriba.tmp");
    fs::write(&tmp_path, format_bookmarks(bookmarks))?;
    fs::rename(&tmp_path, &path)?;
    Ok(())
}

/// Watches `~/.config/gtk-3.0/` and streams updated bookmark lists whenever the file changes.
pub fn watch_bookmarks() -> async_channel::Receiver<Vec<Bookmark>> {
    let (tx, rx) = async_channel::bounded(8);
    let path = bookmarks_path();
    let Some(watch_dir) = path.parent().map(PathBuf::from) else {
        return rx;
    };
    if !watch_dir.exists() {
        return rx;
    }

    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let Ok(mut watcher) = recommended_watcher(move |res| {
        let _ = raw_tx.send(res);
    }) else {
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
            loop {
                if tx.is_closed() {
                    break;
                }
                match raw_rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Ok(event)) => {
                        let touches_bookmarks = event
                            .paths
                            .iter()
                            .any(|p| p.file_name().is_some_and(|n| n == "bookmarks"));
                        if touches_bookmarks
                            && let Ok(updated) = read_bookmarks()
                            && tx.send_blocking(updated).is_err()
                        {
                            break;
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
}
