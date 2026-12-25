use std::future::Future;
use std::pin::Pin;

use crate::{ScribaUri, VfsEntry, VfsError};

/// Aggregate byte size and entry counts returned by `VfsProvider::dir_stats`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirStats {
    pub total_bytes: u64,
    pub file_count: usize,
    pub dir_count: usize,
    pub truncated: bool,
}

/// Single node captured by `VfsProvider::scan_graph` for Graph View.
#[derive(Clone, Debug)]
pub struct GraphScanNode {
    pub entry: VfsEntry,
    pub depth: usize,
    pub parent_idx: Option<usize>,
    pub truncated_children: bool,
}

/// Bounded directory tree snapshot returned by `VfsProvider::scan_graph`.
#[derive(Clone, Debug)]
pub struct GraphSnapshot {
    pub root_uri: ScribaUri,
    pub nodes: Vec<GraphScanNode>,
    pub truncated: bool,
}

/// Boxed `Send` future returned by async trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Streaming directory enumeration channel. Dropping the receiver cancels scanning.
pub type DirStream = async_channel::Receiver<Result<Vec<VfsEntry>, VfsError>>;

/// Live filesystem change notification stream. Dropping the receiver stops watching.
pub type WatchStream = async_channel::Receiver<DirChangeEvent>;

/// Events emitted by local (`inotify`) and remote (`gio::FileMonitor`) watchers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirChangeEvent {
    Created(ScribaUri),
    Modified(ScribaUri),
    Deleted(ScribaUri),
    Renamed { from: ScribaUri, to: ScribaUri },
    NeedsFullReload(ScribaUri),
}

/// Interactive credential/elevation request kind (used by Phase 3 GVfs/LUKS/Polkit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthPromptKind {
    Password,
    UsernameAndPassword,
    LuksPassphrase,
    Question { choices: Vec<String> },
}

/// Interactive prompt emitted by `gio::MountOperation` or UDisks2 toward the UI.
#[derive(Clone, Debug)]
pub struct AuthPrompt {
    pub title: String,
    pub message: String,
    pub kind: AuthPromptKind,
    pub default_user: Option<String>,
    pub default_domain: Option<String>,
}

/// User response sent back to unblock a GVfs mount or LUKS unlock operation.
#[derive(Clone, Debug)]
pub enum AuthResponse {
    Credentials {
        username: Option<String>,
        domain: Option<String>,
        password: String,
        save_in_keyring: bool,
    },
    Choice(usize),
    Cancelled,
}

/// Interactive auth prompt paired with a reply channel back to the GLib/UDisks2 worker.
#[derive(Clone, Debug)]
pub struct AuthRequest {
    pub prompt: AuthPrompt,
    pub reply: async_channel::Sender<AuthResponse>,
}

/// Core filesystem provider abstraction.
///
/// Implemented by `LocalFsProvider` (fast-path for `file://`), `GvfsProvider`
/// (Phase 3 for `smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`,
/// `admin://`, `trash://`), and `CompositeVfsRouter`.
pub trait VfsProvider: Send + Sync {
    /// Returns `true` if this provider handles the given URI scheme.
    fn supports_scheme(&self, scheme: &str) -> bool;

    /// Streams directory entries in chunks. Dropping the returned receiver cancels enumeration.
    fn read_dir(&self, uri: &ScribaUri) -> DirStream;

    /// Fetches metadata for a single node.
    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>>;

    /// Creates a directory (and missing parents when `recursive` is `true`).
    fn create_dir(&self, uri: &ScribaUri, recursive: bool) -> BoxFuture<'_, Result<(), VfsError>>;

    /// Creates an empty file.
    fn create_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>>;

    /// Renames or moves a node within the same provider/mount.
    fn rename(&self, from: &ScribaUri, to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>>;

    /// Permanently removes a file or directory (recursively for directories).
    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>>;

    /// Starts live monitoring of a directory (`inotify` for local, `gio::FileMonitor` for GVfs).
    fn watch(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>>;

    /// Reads up to `max_bytes` from a file for quick preview or MIME sniffing.
    fn read_preview(
        &self,
        uri: &ScribaUri,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>>;

    /// Streams matching entries from subdirectories below `root_uri` (excluding direct
    /// children of `root_uri`, which are already loaded in memory).
    /// Dropping the returned receiver cancels the background scan immediately.
    fn search_recursive(
        &self,
        _root_uri: &ScribaUri,
        _query: &str,
        _show_hidden: bool,
    ) -> DirStream {
        let (_tx, rx) = async_channel::bounded(1);
        rx
    }

    /// Scans a bounded BFS directory tree rooted at `root_uri` for Graph View.
    ///
    /// Returns `Ok(None)` when the provider does not support recursive graph scanning
    /// (allowing the UI to synthesize a 1-level graph from already loaded directory entries).
    fn scan_graph(
        &self,
        _root_uri: &ScribaUri,
        _max_depth: usize,
        _max_nodes: usize,
        _show_hidden: bool,
        _include_files: bool,
    ) -> BoxFuture<'_, Result<Option<GraphSnapshot>, VfsError>> {
        Box::pin(async { Ok(None) })
    }

    /// Updates Unix permission mode bits on a local filesystem entry.
    fn set_permissions(
        &self,
        _uri: &ScribaUri,
        _unix_mode: u32,
    ) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async { Err(VfsError::Other("permissions not supported".into())) })
    }

    /// Computes recursive byte size and item counts for a directory (without following symlinks).
    fn dir_stats(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<DirStats, VfsError>> {
        Box::pin(async { Ok(DirStats::default()) })
    }
}
