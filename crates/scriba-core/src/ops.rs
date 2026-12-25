use crate::ScribaUri;

/// Unique identifier for an enqueued file operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId(pub u64);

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
