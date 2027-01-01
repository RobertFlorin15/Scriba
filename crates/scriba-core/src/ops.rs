use crate::ScribaUri;

/// Unique identifier for an enqueued file operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId(pub u64);

/// Supported archive formats for compression operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

impl ArchiveFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarGz => ".tar.gz",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarGz => ".tar.gz",
        }
    }
}

/// High-level asynchronous file operations managed by the operations queue.
#[derive(Clone, Debug)]
pub enum FileOperation {
    Copy {
        sources: Vec<ScribaUri>,
        destination_dir: ScribaUri,
    },
    Move {
        sources: Vec<ScribaUri>,
        destination_dir: ScribaUri,
    },
    Trash {
        targets: Vec<ScribaUri>,
    },
    RestoreFromTrash {
        targets: Vec<ScribaUri>,
    },
    EmptyTrash,
    DeletePermanent {
        targets: Vec<ScribaUri>,
    },
    ExtractArchive {
        archive: ScribaUri,
        destination_dir: ScribaUri,
    },
    Compress {
        sources: Vec<ScribaUri>,
        archive_path: ScribaUri,
        format: ArchiveFormat,
    },
}

/// Lifecycle state of a queued operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpState {
    Queued,
    Running,
    Paused,
    WaitingForConflict,
    Completed,
    Cancelled,
    Failed(String),
}

/// Progress snapshot streamed to the UI operations drawer.
#[derive(Clone, Debug)]
pub struct OpProgress {
    pub op_id: OpId,
    pub label: String,
    pub state: OpState,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub items_done: usize,
    pub items_total: Option<usize>,
    pub current_item: Option<String>,
    pub bytes_per_sec: u64,
    /// Primary output URI created by a completed operation (e.g. extracted folder/file).
    pub result_uri: Option<ScribaUri>,
}

/// User resolution for a destination conflict during copy/move/extract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictResolution {
    Overwrite,
    Skip,
    Rename(String),
    CancelAll,
}

/// Conflict resolution prompt sent from an operation worker to the UI.
#[derive(Clone, Debug)]
pub struct ConflictRequest {
    pub op_id: OpId,
    pub source: ScribaUri,
    pub destination: ScribaUri,
    pub source_size: u64,
    pub dest_size: u64,
    pub reply: async_channel::Sender<(ConflictResolution, bool)>,
}

/// Async queue interface for pausable, cancellable file operations.
pub trait FileOperationQueue: Send + Sync {
    fn enqueue(&self, op: FileOperation) -> OpId;
    fn pause(&self, id: OpId);
    fn resume(&self, id: OpId);
    fn cancel(&self, id: OpId);
    fn subscribe_progress(&self) -> async_channel::Receiver<OpProgress>;
    fn subscribe_conflicts(&self) -> async_channel::Receiver<ConflictRequest>;
}

const COMPOUND_ARCHIVE_EXTS: &[&str] = &[
    ".tar.gz",
    ".tar.xz",
    ".tar.bz2",
    ".tar.zst",
    ".tar.lzma",
];

const SINGLE_ARCHIVE_EXTS: &[&str] = &[
    ".zip", ".tgz", ".txz", ".tbz2", ".tzst", ".tlz", ".tar", ".gz", ".7z", ".rar",
];

/// Returns `true` if `name` ends with a supported archive extension (case-insensitive)
/// and has a non-empty stem before the longest matching extension.
pub fn is_archive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    COMPOUND_ARCHIVE_EXTS
        .iter()
        .chain(SINGLE_ARCHIVE_EXTS.iter())
        .find_map(|ext| lower.strip_suffix(ext))
        .is_some_and(|prefix| !prefix.trim_end_matches('.').is_empty())
}

/// Strips the archive extension (compound extensions first) while preserving original casing.
/// Falls back to `"extracted"` if nothing remains.
pub fn archive_stem(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let stripped = COMPOUND_ARCHIVE_EXTS
        .iter()
        .chain(SINGLE_ARCHIVE_EXTS.iter())
        .find_map(|ext| lower.strip_suffix(ext).map(|prefix| &name[..prefix.len()]))
        .unwrap_or(name);
    let cleaned = stripped.trim().trim_end_matches('.');
    if cleaned.is_empty() {
        "extracted".to_string()
    } else {
        cleaned.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_and_strips_archive_extensions() {
        assert!(is_archive_filename("proiect.zip"));
        assert!(is_archive_filename("backup.TAR.GZ"));
        assert!(is_archive_filename("notes.txt.gz"));
        assert!(is_archive_filename("data.7z"));
        assert!(is_archive_filename("files.rar"));
        assert!(is_archive_filename("pkg.tar.xz"));
        assert!(!is_archive_filename("readme.md"));
        assert!(!is_archive_filename("photo.png"));
        assert!(!is_archive_filename(".zip"));
        assert!(!is_archive_filename("..zip"));
        assert!(!is_archive_filename(".tar.gz"));

        assert_eq!(archive_stem("proiect.zip"), "proiect");
        assert_eq!(archive_stem("backup.TAR.GZ"), "backup");
        assert_eq!(archive_stem("notes.txt.gz"), "notes.txt");
        assert_eq!(archive_stem("My Archive.tar.zst"), "My Archive");
        assert_eq!(archive_stem(".zip"), "extracted");
    }
}
