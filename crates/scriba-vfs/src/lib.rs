//! Filesystem providers, routing, live directory watching, and async operations queue.

pub mod gvfs;
pub mod local;
pub mod ops_queue;
pub mod router;

pub use gvfs::GvfsProvider;
pub use local::LocalFsProvider;
pub use ops_queue::OpQueueEngine;
pub use router::CompositeVfsRouter;
