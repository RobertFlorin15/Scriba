//! Pure domain types, URI representation, and core abstraction traits for Scriba.
//!
//! This crate intentionally has zero dependencies on GPUI, GLib/GIO, D-Bus,
//! `notify`, or `rustix` so that `scriba-ui`, `scriba-vfs`, and
//! `scriba-linux-interop` remain strictly decoupled.

pub mod cloud;
pub mod error;
pub mod git;
pub mod interop;
pub mod node;
pub mod ops;
pub mod query;
pub mod uri;
pub mod vfs;
pub mod volume;

pub use cloud::{
    CloudAccountStatus, CloudProviderId, DriveStorageQuota, GitHubRepoSummary, GitHubService,
    GoogleDriveService,
};
pub use error::{InteropError, VfsError};
pub use git::{
    GitBranchInfo, GitCommitSummary, GitDiffLine, GitDiffLineKind, GitDiffView, GitFileChange,
    GitFileState, GitProvider, GitRepoSnapshot,
};
pub use interop::{
    ClipboardAction, DesktopApp, DesktopInterop, FileChooserChoice, FileChooserFilter,
    FileChooserKind, FileChooserRequest, FileChooserResponse, FileClipboardPayload,
    FileFilterRule, FileManagerCommand, PortalAppearance, PortalThemePreference, RgbColor,
    ThumbnailSize,
};
pub use node::{FileKind, VfsEntry, VfsNode};
pub use ops::{
    ArchiveFormat, ConflictRequest, ConflictResolution, FileOperation, FileOperationQueue, OpId,
    OpProgress, OpState, archive_stem, is_archive_filename,
};
pub use query::{
    Bookmark, FilterSpec, SortDirection, SortField, SortSpec, UserDirs, compute_search_indices,
    compute_visible_indices, search_match_rank,
};
pub use uri::ScribaUri;
pub use vfs::{
    AuthPrompt, AuthPromptKind, AuthRequest, AuthResponse, BoxFuture, DirChangeEvent, DirStats,
    DirStream, GraphScanNode, GraphSnapshot, VfsProvider, WatchStream,
};
pub use volume::{VolumeEvent, VolumeInfo, VolumeKind, VolumeManager};
