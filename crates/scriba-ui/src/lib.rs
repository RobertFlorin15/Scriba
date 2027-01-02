pub mod config;
pub mod format;
pub mod icons;
pub mod keymap;
pub mod state;
pub mod theme;
pub mod views;

use std::sync::{Arc, Mutex};

use gpui::SharedString;
use scriba_core::{
    AuthRequest, DesktopInterop, FileManagerCommand, FileOperationQueue, GitHubService,
    GitProvider, GoogleDriveService, PortalAppearance, VfsProvider, VolumeManager,
};

pub use config::{ScribaConfig, ThemeMode};
pub use views::workspace_view::{
    WindowLaunchOptions, WorkspaceView, open_file_chooser_window, open_workspace_window,
    start_file_manager_dispatcher,
};

type ThemeBroadcasterState = (PortalAppearance, Vec<async_channel::Sender<PortalAppearance>>);

/// Fan-out broadcaster so multiple workspace windows all receive live portal theme updates.
#[derive(Clone)]
pub struct ThemeBroadcaster {
    state: Arc<Mutex<ThemeBroadcasterState>>,
}

impl ThemeBroadcaster {
    pub fn new(rx: async_channel::Receiver<PortalAppearance>) -> Self {
        let mut latest = PortalAppearance::default();
        while let Ok(initial) = rx.try_recv() {
            latest = initial;
        }
        let state = Arc::new(Mutex::new((latest, Vec::<async_channel::Sender<PortalAppearance>>::new())));
        let state_bg = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("scriba-theme-fanout".into())
            .spawn(move || {
                while let Ok(appearance) = rx.recv_blocking() {
                    let Ok(mut guard) = state_bg.lock() else {
                        break;
                    };
                    guard.0 = appearance;
                    guard.1.retain(|tx| {
                        if tx.is_closed() {
                            return false;
                        }
                        let _ = tx.try_send(appearance);
                        true
                    });
                }
            });
        Self { state }
    }

    /// Returns the most recently observed portal appearance and a fresh subscriber channel.
    pub fn subscribe(&self) -> (PortalAppearance, async_channel::Receiver<PortalAppearance>) {
        let (tx, rx) = async_channel::bounded(8);
        let latest = if let Ok(mut guard) = self.state.lock() {
            guard.1.push(tx);
            guard.0
        } else {
            PortalAppearance::default()
        };
        (latest, rx)
    }
}

/// Optional platform hook used to raise a window with an external Wayland activation token.
pub type WindowActivateHook = Arc<dyn Fn(&gpui::Window, &str) + Send + Sync>;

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
    pub theme_events: ThemeBroadcaster,
    pub activate_window_hook: Option<WindowActivateHook>,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}
