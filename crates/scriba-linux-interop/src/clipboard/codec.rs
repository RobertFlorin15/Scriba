use scriba_core::{ClipboardAction, FileClipboardPayload, ScribaUri};

/// Encodes a payload in GNOME's `x-special/gnome-copied-files` format.
pub fn encode_gnome_copied_files(payload: &FileClipboardPayload) -> String {
    let verb = match payload.action {
        ClipboardAction::Copy => "copy",
        ClipboardAction::Cut => "cut",
    };
    let mut out = String::from(verb);
    for uri in &payload.uris {
        out.push('\n');
        out.push_str(uri.as_str());
    }
    out
}

/// Decodes GNOME's `x-special/gnome-copied-files` payload.
pub fn decode_gnome_copied_files(raw: &str) -> Option<FileClipboardPayload> {
    let cleaned = raw.replace('\0', "");
    let mut lines = cleaned.lines().map(str::trim).filter(|l| !l.is_empty());
    let action = match lines.next()? {
        "copy" => ClipboardAction::Copy,
        "cut" => ClipboardAction::Cut,
        _ => return None,
    };
    let uris: Vec<ScribaUri> = lines.filter_map(|l| ScribaUri::parse(l).ok()).collect();
    if uris.is_empty() {
        return None;
    }
    Some(FileClipboardPayload { action, uris })
}

/// Encodes URIs according to RFC 2483 `text/uri-list`.
pub fn encode_uri_list(uris: &[ScribaUri]) -> String {
    let mut out = String::new();
    for uri in uris {
        out.push_str(uri.as_str());
        out.push_str("\r\n");
    }
    out
}

/// Decodes RFC 2483 `text/uri-list` (ignoring blank lines and `#` comments).
pub fn decode_uri_list(raw: &str) -> Vec<ScribaUri> {
    let cleaned = raw.replace('\0', "");
    cleaned
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| ScribaUri::parse(l).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnome_copied_files_round_trip() {
        let payload = FileClipboardPayload {
            action: ClipboardAction::Cut,
            uris: vec![
                ScribaUri::parse("file:///home/robert/My%20File.txt").unwrap(),
                ScribaUri::parse("sftp://host/var/log").unwrap(),
            ],
        };
        let encoded = encode_gnome_copied_files(&payload);
        assert!(encoded.starts_with("cut\n"));
        assert_eq!(decode_gnome_copied_files(&encoded), Some(payload));
    }

    #[test]
    fn uri_list_ignores_comments_and_crlf() {
        let raw = "# comment\r\nfile:///tmp/a.txt\r\n\r\nfile:///tmp/b%20c.txt\r\n";
        let uris = decode_uri_list(raw);
        assert_eq!(uris.len(), 2);
        assert_eq!(uris[1].display_path(), "/tmp/b c.txt");
    }

    #[test]
    fn decoders_strip_embedded_nul_bytes() {
        let gnome = "copy\nfile:///tmp/a.txt\0\nfile:///tmp/b.txt\0";
        let decoded = decode_gnome_copied_files(gnome).unwrap();
        assert_eq!(decoded.action, ClipboardAction::Copy);
        assert_eq!(decoded.uris.len(), 2);
        assert_eq!(decoded.uris[0].display_path(), "/tmp/a.txt");
        assert_eq!(decoded.uris[1].display_path(), "/tmp/b.txt");

        let uri_list = "file:///tmp/one.txt\0\r\nfile:///tmp/two.txt\0";
        let uris = decode_uri_list(uri_list);
        assert_eq!(uris.len(), 2);
        assert_eq!(uris[1].display_path(), "/tmp/two.txt");
    }
}
