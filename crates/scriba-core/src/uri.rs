use std::fmt;
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};

use crate::VfsError;

/// Characters percent-encoded in URI path segments (preserving `/`).
const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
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

/// Characters percent-encoded when normalizing non-`file://` URIs (leaves existing `%xx` intact).
const NON_FILE_ENCODE_SET: &AsciiSet = &CONTROLS.add(b' ');

/// Normalized RFC 3986 percent-encoded URI used across all Scriba crates.
///
/// Supported schemes include `file://`, `smb://`, `sftp://`, `dav://`, `mtp://`,
/// `google-drive://`, `trash://`, and `admin://`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScribaUri(String);

impl ScribaUri {
    /// Parses either a URI (`scheme://...`) or an absolute local path (`/foo/bar`).
    pub fn parse(raw: &str) -> Result<Self, VfsError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(VfsError::InvalidUri("empty URI".into()));
        }

        if let Some((scheme, rest)) = trimmed.split_once("://") {
            let valid_scheme = !scheme.is_empty()
                && scheme.bytes().enumerate().all(|(i, b)| {
                    if i == 0 {
                        b.is_ascii_alphabetic()
                    } else {
                        b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')
                    }
                });
            if !valid_scheme {
                return Err(VfsError::InvalidUri(format!("invalid scheme: {scheme}")));
            }
            if scheme.eq_ignore_ascii_case("file") {
                let path = if rest.is_empty() {
                    "/"
                } else if rest.starts_with('/') {
                    rest
                } else {
                    let (host, tail) = rest.split_once('/').unwrap_or((rest, "/"));
                    if host.eq_ignore_ascii_case("localhost") {
                        tail
                    } else {
                        return Err(VfsError::InvalidUri(format!(
                            "unsupported host in file:// URI: {host}"
                        )));
                    }
                };
                let normalized = normalize_slashes(&percent_decode_str(path).decode_utf8_lossy());
                let abs = if normalized.starts_with('/') {
                    normalized
                } else {
                    format!("/{normalized}")
                };
                return Ok(Self::from_local_path(Path::new(&abs)));
            }
            let encoded_rest = utf8_percent_encode(rest, NON_FILE_ENCODE_SET);
            let normalized = format!("{}://{}", scheme.to_ascii_lowercase(), encoded_rest);
            return Ok(Self(normalized));
        }

        if trimmed.starts_with('/') {
            return Ok(Self::from_local_path(Path::new(trimmed)));
        }

        Err(VfsError::InvalidUri(format!(
            "expected absolute path or URI with scheme://, got: {trimmed}"
        )))
    }

    /// Creates a `file://` URI from a local filesystem path.
    pub fn from_local_path(path: &Path) -> Self {
        let raw = path.to_string_lossy();
        let normalized = normalize_local_path(&raw);
        let encoded = utf8_percent_encode(&normalized, PATH_ENCODE_SET).to_string();
        Self(format!("file://{encoded}"))
    }

    /// Converts a `file://` URI back into a local [`PathBuf`].
    pub fn to_local_path(&self) -> Option<PathBuf> {
        let rest = self.0.strip_prefix("file://")?;
        let decoded = percent_decode_str(rest).decode_utf8_lossy();
        let path_str = if decoded.is_empty() {
            "/"
        } else {
            decoded.as_ref()
        };
        Some(PathBuf::from(path_str))
    }

    /// Returns the raw percent-encoded URI string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the lowercase URI scheme (without `://`).
    pub fn scheme(&self) -> &str {
        self.0
            .split_once("://")
            .map(|(s, _)| s)
            .unwrap_or("file")
    }

    /// Returns `true` if this URI points to the local `file://` fast-path.
    pub fn is_local_file(&self) -> bool {
        self.scheme() == "file"
    }

    /// Returns a human-readable path for display in path bars and status bars.
    pub fn display_path(&self) -> String {
        if let Some(local) = self.to_local_path() {
            local.to_string_lossy().into_owned()
        } else {
            percent_decode_str(&self.0).decode_utf8_lossy().into_owned()
        }
    }

    /// Returns the final segment name (decoded), or `/` for root.
    pub fn file_name(&self) -> Option<String> {
        if let Some(local) = self.to_local_path() {
            if local == Path::new("/") {
                return Some("/".into());
            }
            return local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
        }

        let (_, rest) = self.0.split_once("://")?;
        let trimmed = rest.trim_end_matches('/');
        if trimmed.is_empty() {
            return Some(format!("{}://", self.scheme()));
        }
        let seg = trimmed.rsplit('/').next().unwrap_or(trimmed);
        Some(percent_decode_str(seg).decode_utf8_lossy().into_owned())
    }

    /// Returns the parent directory URI, or `None` when already at root.
    pub fn parent(&self) -> Option<Self> {
        if let Some(local) = self.to_local_path() {
            let parent = local.parent()?;
            return Some(Self::from_local_path(parent));
        }

        let (scheme, rest) = self.0.split_once("://")?;
        let trimmed = rest.trim_end_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        match trimmed.rsplit_once('/') {
            Some(("", _)) => Some(Self(format!("{scheme}:///"))),
            Some((prefix, _)) => Some(Self(format!("{scheme}://{prefix}"))),
            None => Some(Self(format!("{scheme}:///"))),
        }
    }

    /// Appends a single child path segment to this URI.
    pub fn join(&self, segment: &str) -> Self {
        let seg = segment.trim_matches('/');
        if seg.is_empty() {
            return self.clone();
        }
        if let Some(mut local) = self.to_local_path() {
            local.push(seg);
            return Self::from_local_path(&local);
        }

        let encoded = utf8_percent_encode(seg, PATH_ENCODE_SET).to_string();
        if self.0.ends_with('/') {
            Self(format!("{}{}", self.0, encoded))
        } else {
            Self(format!("{}/{}", self.0, encoded))
        }
    }

    /// Decomposes this URI into clickable `(label, uri)` breadcrumb segments.
    pub fn breadcrumbs(&self) -> Vec<(String, Self)> {
        if let Some(local) = self.to_local_path() {
            let mut crumbs = Vec::new();
            let mut accum = PathBuf::from("/");
            crumbs.push(("/".into(), Self::from_local_path(&accum)));
            for comp in local.components() {
                if let std::path::Component::Normal(seg) = comp {
                    accum.push(seg);
                    crumbs.push((
                        seg.to_string_lossy().into_owned(),
                        Self::from_local_path(&accum),
                    ));
                }
            }
            return crumbs;
        }

        let mut crumbs = Vec::new();
        let Some((scheme, rest)) = self.0.split_once("://") else {
            return vec![(self.display_path(), self.clone())];
        };
        let root_uri = Self(format!("{scheme}:///"));
        crumbs.push((format!("{scheme}://"), root_uri));

        let mut accum = format!("{scheme}://");
        for (idx, seg) in rest.split('/').filter(|s| !s.is_empty()).enumerate() {
            if idx == 0 && !rest.starts_with('/') {
                accum.push_str(seg);
            } else {
                accum.push('/');
                accum.push_str(seg);
            }
            let label = percent_decode_str(seg).decode_utf8_lossy().into_owned();
            crumbs.push((label, Self(accum.clone())));
        }
        crumbs
    }
}

impl fmt::Display for ScribaUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn normalize_local_path(raw: &str) -> String {
    let slashes = normalize_slashes(raw);
    let mut parts: Vec<&str> = Vec::new();
    for seg in slashes.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn normalize_slashes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_slash = false;
    for ch in raw.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_path_round_trip_with_spaces_and_unicode() {
        let path = Path::new("/home/robert/My Docs/café #1 (100%).txt");
        let uri = ScribaUri::from_local_path(path);
        assert!(uri.is_local_file());
        assert_eq!(uri.scheme(), "file");
        assert!(uri.as_str().contains("%20"));
        assert!(uri.as_str().contains("%23"));
        assert!(uri.as_str().contains("%25"));
        assert_eq!(uri.to_local_path().as_deref(), Some(path));
        assert_eq!(uri.file_name().as_deref(), Some("café #1 (100%).txt"));
    }

    #[test]
    fn root_parent_and_join() {
        let root = ScribaUri::from_local_path(Path::new("/"));
        assert_eq!(root.as_str(), "file:///");
        assert_eq!(root.parent(), None);
        assert_eq!(root.file_name().as_deref(), Some("/"));

        let docs = root.join("home").join("robert").join("Documents");
        assert_eq!(docs.display_path(), "/home/robert/Documents");
        assert_eq!(
            docs.parent().map(|u| u.display_path()).as_deref(),
            Some("/home/robert")
        );
    }

    #[test]
    fn breadcrumbs_for_local_and_virtual_uris() {
        let local = ScribaUri::parse("/home/robert/Docs").unwrap();
        let crumbs = local.breadcrumbs();
        let labels: Vec<&str> = crumbs.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["/", "home", "robert", "Docs"]);
        assert_eq!(crumbs[2].1.display_path(), "/home/robert");

        let sftp = ScribaUri::parse("sftp://server.local/var/log").unwrap();
        let sftp_crumbs = sftp.breadcrumbs();
        let sftp_labels: Vec<&str> = sftp_crumbs.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(sftp_labels, vec!["sftp://", "server.local", "var", "log"]);
        assert_eq!(sftp.scheme(), "sftp");
        assert!(!sftp.is_local_file());
    }

    #[test]
    fn parse_other_supported_schemes() {
        for raw in [
            "smb://nas.local/share",
            "dav://cloud.example/remote.php/webdav",
            "mtp://Pixel_9/",
            "google-drive://user@gmail.com/",
            "trash:///",
            "admin:///etc",
        ] {
            let parsed = ScribaUri::parse(raw).unwrap();
            assert!(!parsed.is_local_file());
            assert_eq!(parsed.as_str(), raw);
        }
        assert!(ScribaUri::parse("relative/path").is_err());
        assert!(ScribaUri::parse("").is_err());
    }

    #[test]
    fn parse_file_uri_with_percent_encoding() {
        let uri = ScribaUri::parse("file:///home/robert/My%20Folder/").unwrap();
        assert_eq!(uri.display_path(), "/home/robert/My Folder");
        assert_eq!(uri.as_str(), "file:///home/robert/My%20Folder");
    }

    #[test]
    fn parse_file_uri_localhost_and_reject_remote_host() {
        let uri = ScribaUri::parse("file://localhost/home/robert/Docs").unwrap();
        assert_eq!(uri.display_path(), "/home/robert/Docs");
        let uri_ci = ScribaUri::parse("file://LOCALHOST/tmp/a").unwrap();
        assert_eq!(uri_ci.display_path(), "/tmp/a");
        let uri_root = ScribaUri::parse("file://localhost").unwrap();
        assert_eq!(uri_root.display_path(), "/");
        assert!(ScribaUri::parse("file://otherhost/etc/passwd").is_err());
    }

    #[test]
    fn rejects_leading_digit_scheme_encodes_spaces_and_normalizes_dots() {
        assert!(ScribaUri::parse("1abc://example/path").is_err());
        assert!(ScribaUri::parse("9-scheme://x").is_err());

        let smb = ScribaUri::parse("smb://nas.local/My Share/dir").unwrap();
        assert_eq!(smb.as_str(), "smb://nas.local/My%20Share/dir");
        assert_eq!(
            smb.parent().map(|u| u.as_str().to_string()).as_deref(),
            Some("smb://nas.local/My%20Share")
        );

        let gh = ScribaUri::parse("github://owner/repo/src").unwrap();
        assert_eq!(gh.parent().unwrap().as_str(), "github://owner/repo");
        assert_eq!(
            gh.parent().unwrap().parent().unwrap().as_str(),
            "github://owner"
        );
        assert_eq!(
            gh.parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .as_str(),
            "github:///"
        );

        let norm = ScribaUri::from_local_path(Path::new("/a/./b/../c/../../d/"));
        assert_eq!(norm.display_path(), "/d");
        let root_clamp = ScribaUri::from_local_path(Path::new("/../../../"));
        assert_eq!(root_clamp.display_path(), "/");
    }
}
