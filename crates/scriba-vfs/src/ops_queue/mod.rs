//! Phase 2 placeholder for the async file operations queue (`OpQueueEngine`).
//!
//! Planned capabilities:
//! - Bounded worker pool executing `FileOperation::{Copy, Move, Trash, RestoreFromTrash,
//!   EmptyTrash, DeletePermanent, ExtractArchive}`.
//! - Linux fast-path copy via `copy_file_range` / `FICLONE` reflink (`rustix`).
//! - Pause / resume / cancel controls and interactive `ConflictRequest` resolution.
