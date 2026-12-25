//! Pure GPUI 0.3 frontend for Scriba.
//!
//! Strictly decoupled from OS and filesystem crates: depends only on `gpui`
//! and `scriba-core`.

pub mod format;
pub mod keymap;
pub mod state;
pub mod theme;
pub mod views;

use std::sync::Arc;

use scriba_core::{DesktopInterop, FileOperationQueue, VfsProvider, VolumeManager};

pub use views::workspace_view::WorkspaceView;

/// Injected backend services passed from `scriba-app` into `WorkspaceView`.
#[derive(Clone)]
pub struct AppServices {
    pub vfs: Arc<dyn VfsProvider>,
    pub interop: Arc<dyn DesktopInterop>,
    pub volumes: Arc<dyn VolumeManager>,
    pub ops: Arc<dyn FileOperationQueue>,
}
