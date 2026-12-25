use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Focusable, QuitMode, TaskExt, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, px, size,
};
use gpui_platform::application;
use scriba_core::{DesktopInterop, ScribaUri};
use scriba_integrations::{GitHubProvider, GoogleDriveProvider, LocalGitProvider};
use scriba_linux_interop::{
    LinuxDesktopInterop, LinuxVolumeManager, TrashVfsProvider, start_file_manager1_service,
    watch_portal_appearance,
};
use scriba_ui::{AppServices, WorkspaceView, keymap};
use scriba_vfs::{CompositeVfsRouter, GvfsProvider, LocalFsProvider, OpQueueEngine};

fn main() {
    let mut initial_arg: Option<String> = None;
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "scriba {} — GPU-accelerated Linux file manager\n\n\
                     USAGE:\n  scriba [PATH|URI]\n\n\
                     OPTIONS:\n  -h, --help       Show this help message\n  -V, --version    Show version",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            "-V" | "--version" => {
                println!("scriba {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => {
                initial_arg = Some(other.to_string());
            }
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,scriba=info,fontdb=error")),
        )
        .init();

    let interop = Arc::new(LinuxDesktopInterop::new());
    let volumes = Arc::new(LinuxVolumeManager::new());
    let gvfs = Arc::new(GvfsProvider::new());
    let auth_requests = gvfs.subscribe_auth_requests();
    let file_manager_commands = start_file_manager1_service();
    let theme_events = watch_portal_appearance();

    let mut router = CompositeVfsRouter::new(Arc::new(LocalFsProvider::new()));
    let github = Arc::new(GitHubProvider::new());
    let gdrive = Arc::new(GoogleDriveProvider::new());
    router.register_provider(Arc::new(TrashVfsProvider::new()));
    router.register_provider(github.clone());
    router.register_provider(gdrive.clone());
    router.register_provider(gvfs);
    let vfs = Arc::new(router);
    let ops = Arc::new(OpQueueEngine::new(interop.clone()));
    let git = Arc::new(LocalGitProvider::new());

    let initial_uri = initial_arg
        .and_then(|raw| {
            ScribaUri::parse(&raw).ok().or_else(|| {
                std::fs::canonicalize(PathBuf::from(raw))
                    .ok()
                    .map(|p| ScribaUri::from_local_path(&p))
            })
        })
        .unwrap_or_else(|| interop.user_dirs().home);

    let ui_font = resolve_system_font("sans-serif", "Noto Sans");
    let mono_font = resolve_system_font("monospace", "DejaVu Sans Mono");

    let services = AppServices {
        vfs,
        interop,
        volumes,
        ops,
        git,
        github,
        gdrive,
        auth_requests,
        file_manager_commands,
        theme_events,
        ui_font,
        mono_font,
    };

    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            keymap::register_keybindings(cx);

            let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
            let services_for_win = services.clone();
            let uri_for_win = initial_uri.clone();

            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Scriba".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Transparent,
                    app_id: Some("io.github.scriba.Scriba".into()),
                    ..Default::default()
                },
                move |window, cx| {
                    let view = cx.new(|cx| WorkspaceView::new(services_for_win, uri_for_win, cx));
                    window.focus(&view.read(cx).focus_handle(cx), cx);
                    view
                },
            )
            .detach_and_log_err(cx);
        });
}

fn resolve_system_font(pattern: &str, fallback: &'static str) -> gpui::SharedString {
    std::process::Command::new("fc-match")
        .args(["--format=%{family}", pattern])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
        .map(gpui::SharedString::from)
        .unwrap_or_else(|| gpui::SharedString::from(fallback))
}
