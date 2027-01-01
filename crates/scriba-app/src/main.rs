use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, QuitMode};
use gpui_platform::application;
use scriba_core::{DesktopInterop, ScribaUri};
use scriba_integrations::{GitHubProvider, GoogleDriveProvider, LocalGitProvider};
use scriba_linux_interop::{
    LinuxDesktopInterop, LinuxVolumeManager, TrashVfsProvider, start_file_manager1_service,
    watch_portal_appearance,
};
use scriba_ui::{AppServices, ThemeBroadcaster, WindowLaunchOptions, keymap, open_workspace_window};
use scriba_vfs::{CompositeVfsRouter, GvfsProvider, LocalFsProvider, OpQueueEngine};

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Version,
    Open(Vec<String>),
}

fn parse_cli_args(args: impl IntoIterator<Item = String>) -> CliAction {
    let mut paths = Vec::new();
    let mut after_double_dash = false;
    for arg in args {
        if after_double_dash {
            paths.push(arg);
            continue;
        }
        match arg.as_str() {
            "-h" | "--help" => return CliAction::Help,
            "-V" | "--version" => return CliAction::Version,
            "--" => after_double_dash = true,
            _ => paths.push(arg),
        }
    }
    CliAction::Open(paths)
}

fn resolve_arg_to_uri(raw: String) -> Option<ScribaUri> {
    ScribaUri::parse(&raw).ok().or_else(|| {
        std::fs::canonicalize(PathBuf::from(raw))
            .ok()
            .map(|p| ScribaUri::from_local_path(&p))
    })
}

fn main() {
    let raw_args = match parse_cli_args(std::env::args().skip(1)) {
        CliAction::Help => {
            println!(
                "scriba {} — GPU-accelerated Linux file manager\n\n\
                 USAGE:\n  scriba [PATH|URI]...\n\n\
                 OPTIONS:\n  -h, --help       Show this help message\n  -V, --version    Show version",
                env!("CARGO_PKG_VERSION")
            );
            return;
        }
        CliAction::Version => {
            println!("scriba {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        CliAction::Open(paths) => paths,
    };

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
    let theme_events = ThemeBroadcaster::new(watch_portal_appearance());

    let mut router = CompositeVfsRouter::new(Arc::new(LocalFsProvider::new()));
    let github = Arc::new(GitHubProvider::new());
    let gdrive = Arc::new(GoogleDriveProvider::new());
    router.register_provider(Arc::new(TrashVfsProvider::new()));
    router.register_provider(github.clone());
    router.register_provider(gdrive.clone());
    router.register_provider(gvfs);
    let vfs = Arc::new(router);
    let ops = Arc::new(OpQueueEngine::with_vfs(interop.clone(), vfs.clone()));
    let git = Arc::new(LocalGitProvider::new());

    let mut resolved_uris: Vec<ScribaUri> = raw_args
        .into_iter()
        .filter_map(resolve_arg_to_uri)
        .collect();
    let initial_uri = if resolved_uris.is_empty() {
        interop.user_dirs().home
    } else {
        resolved_uris.remove(0)
    };
    let launch_options = WindowLaunchOptions {
        extra_tabs: resolved_uris,
        ..Default::default()
    };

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
            open_workspace_window(services, initial_uri, launch_options, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_double_dash_and_multiple_uris() {
        assert_eq!(parse_cli_args(["-h".into()]), CliAction::Help);
        assert_eq!(parse_cli_args(["--version".into()]), CliAction::Version);
        assert_eq!(
            parse_cli_args(["/tmp".into(), "file:///home".into()]),
            CliAction::Open(vec!["/tmp".into(), "file:///home".into()])
        );
        assert_eq!(
            parse_cli_args(["--".into(), "-h".into(), "--version".into()]),
            CliAction::Open(vec!["-h".into(), "--version".into()])
        );
    }
}
