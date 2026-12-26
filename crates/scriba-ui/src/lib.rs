pub mod config;
pub mod format;
pub mod icons;
pub mod keymap;
pub mod state;
pub mod theme;
pub mod views;

use std::sync::Arc;

use gpui::SharedString;
use scriba_core::{
    AuthRequest, DesktopInterop, FileManagerCommand, FileOperationQueue, GitHubService,
    GitProvider, GoogleDriveService, PortalAppearance, VfsProvider, VolumeManager,
};

pub use config::{ScribaConfig, ThemeMode};
pub use views::workspace_view::{WindowLaunchOptions, WorkspaceView, open_workspace_window};

/// Injected backend services passed from `scriba-app` into `WorkspaceView`.
#[derive(Clone)]
pub struct AppServices {
    pub vfs: Arc<dyn VfsProvider>,
    pub interop: Arc<dyn DesktopInterop>,
    pub volumes: Arc<dyn VolumeManager>,
    pub ops: Arc<dyn FileOperationQueue>,
    pub git: Arc<dyn GitProvider>,
    pub github: Arc<dyn GitHubService>,
    pub gdrive: Arc<dyn GoogleDriveService>,
    pub auth_requests: async_channel::Receiver<AuthRequest>,
    pub file_manager_commands: async_channel::Receiver<FileManagerCommand>,
    pub theme_events: async_channel::Receiver<PortalAppearance>,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}
