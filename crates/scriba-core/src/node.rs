use std::time::SystemTime;

use crate::ScribaUri;

/// Classification of a filesystem object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Directory,
    Symlink { target_is_dir: bool, broken: bool },
    BlockDevice,
    CharDevice,
    Fifo,
    Socket,
    MountPoint,
    Other,
}

impl FileKind {
    /// Returns `true` for directories, mount points, and symlinks pointing to directories.
    pub fn is_dir_like(self) -> bool {
        matches!(
            self,
            Self::Directory
                | Self::MountPoint
                | Self::Symlink {
                    target_is_dir: true,
                    ..
                }
        )
    }

    /// Short uppercase badge label suitable for dense table views.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Directory => "DIR",
            Self::MountPoint => "MNT",
            Self::Symlink { broken: true, .. } => "BRK",
            Self::Symlink { .. } => "LNK",
            Self::File => "FIL",
            Self::BlockDevice => "BLK",
            Self::CharDevice => "CHR",
            Self::Fifo => "FIF",
            Self::Socket => "SCK",
            Self::Other => "OTH",
        }
    }
}

/// Read-only view of any filesystem object (local, GVfs remote, trash item, or archive entry).
pub trait VfsNode: Send + Sync {
    fn uri(&self) -> &ScribaUri;
    fn name(&self) -> &str;
    fn display_name(&self) -> &str;
    fn kind(&self) -> FileKind;
    fn size(&self) -> u64;
    fn modified(&self) -> Option<SystemTime>;
    fn accessed(&self) -> Option<SystemTime>;
    fn created(&self) -> Option<SystemTime>;
    fn mime_type(&self) -> Option<&str>;
    fn icon_name(&self) -> Option<&str>;
    fn is_hidden(&self) -> bool;
    fn is_readable(&self) -> bool;
    fn is_writable(&self) -> bool;
    fn unix_mode(&self) -> Option<u32>;
}

/// Compact, cache-friendly concrete entry stored in `DirModel` (`Arc<Vec<VfsEntry>>`).
#[derive(Clone, Debug)]
pub struct VfsEntry {
    pub uri: ScribaUri,
    pub name: String,
    pub display_name: Option<String>,
    pub kind: FileKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub mime_type: Option<String>,
    pub icon_name: Option<String>,
    pub is_hidden: bool,
    pub is_readable: bool,
    pub is_writable: bool,
    pub unix_mode: Option<u32>,
    pub symlink_target: Option<String>,
    pub trash_orig_path: Option<String>,
    pub trash_deleted_at: Option<SystemTime>,
}

impl VfsEntry {
    /// Returns `true` if this entry can be entered like a directory.
    pub fn is_dir_like(&self) -> bool {
        self.kind.is_dir_like()
    }

    /// Returns the file extension if present (excluding dir-like entries and dotfiles without a stem).
    pub fn extension(&self) -> Option<&str> {
        if self.is_dir_like() {
            return None;
        }
        let (stem, ext) = self.name.rsplit_once('.')?;
        if stem.trim_start_matches('.').is_empty() {
            return None;
        }
        if ext.is_empty() { None } else { Some(ext) }
    }
}

impl VfsNode for VfsEntry {
    fn uri(&self) -> &ScribaUri {
        &self.uri
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn display_name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }

    fn kind(&self) -> FileKind {
        self.kind
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    fn accessed(&self) -> Option<SystemTime> {
        self.accessed
    }

    fn created(&self) -> Option<SystemTime> {
        self.created
    }

    fn mime_type(&self) -> Option<&str> {
        self.mime_type.as_deref()
    }

    fn icon_name(&self) -> Option<&str> {
        self.icon_name.as_deref()
    }

    fn is_hidden(&self) -> bool {
        self.is_hidden
    }

    fn is_readable(&self) -> bool {
        self.is_readable
    }

    fn is_writable(&self) -> bool {
        self.is_writable
    }

    fn unix_mode(&self) -> Option<u32> {
        self.unix_mode
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn mk(name: &str, kind: FileKind) -> VfsEntry {
        VfsEntry {
            uri: ScribaUri::from_local_path(Path::new("/tmp")).join(name),
            name: name.into(),
            display_name: None,
            kind,
            size: 0,
            modified: None,
            accessed: None,
            created: None,
            mime_type: None,
            icon_name: None,
            is_hidden: false,
            is_readable: true,
            is_writable: true,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        }
    }

    #[test]
    fn extension_skips_dir_symlinks_and_dot_only_stems() {
        assert_eq!(
            mk(
                "linked.dir",
                FileKind::Symlink {
                    target_is_dir: true,
                    broken: false,
                },
            )
            .extension(),
            None
        );
        assert_eq!(mk(".bashrc", FileKind::File).extension(), None);
        assert_eq!(mk("..foo", FileKind::File).extension(), None);
        assert_eq!(mk(".foo.txt", FileKind::File).extension(), Some("txt"));
        assert_eq!(mk("report.pdf", FileKind::File).extension(), Some("pdf"));
    }
}
