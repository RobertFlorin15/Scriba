use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

static NEXT_THUMBNAIL_EPOCH: AtomicU64 = AtomicU64::new(1);

fn next_thumbnail_epoch() -> u64 {
    NEXT_THUMBNAIL_EPOCH.fetch_add(1, Ordering::Relaxed)
}

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Bounds, BoxShadow, Context, Corners, CursorStyle,
    Decorations, FocusHandle, Focusable, Global, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Render,
    ResizeEdge, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, StyledImage,
    Subscription, Task, TitlebarOptions, WeakEntity, Window, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowDecorations, WindowHandle, WindowOptions, div, img,
    prelude::FluentBuilder, px, size, transparent_black,
};
use scriba_core::{
    ArchiveFormat, AuthPromptKind, AuthRequest, AuthResponse, Bookmark, ClipboardAction,
    CloudAccountStatus, ConflictRequest, ConflictResolution, DesktopApp, DriveStorageQuota,
    FileChooserKind, FileChooserRequest, FileChooserResponse, FileClipboardPayload, FileKind,
    FileManagerCommand, FileOperation, GitHubRepoSummary, GitRepoSnapshot, OpId, OpProgress,
    OpState, PortalAppearance, PortalThemePreference, ScribaUri, SortDirection, SortField,
    SortSpec, ThumbnailSize, UserDirs, VfsEntry, VolumeInfo, compute_search_indices,
    is_archive_filename,
};

use crate::AppServices;
use crate::config::{ScribaConfig, ThemeMode};
use crate::icons::{
    ICON_CHEVRON_DOWN_SVG, ICON_CHEVRON_LEFT_SVG, ICON_CHEVRON_RIGHT_SVG, ICON_CLOSE_SM_SVG,
    ICON_EXTERNAL_LINK_SVG, ICON_FOLDER_PLUS_SVG, ICON_GIT_BRANCH_SVG, ICON_GITHUB_SVG,
    ICON_GRAPH_SVG, ICON_GRID_SVG, ICON_LIST_SVG, ICON_MENU_SVG, ICON_PLUS_SVG, ICON_SEARCH_SVG,
    ICON_SIDEBAR_SVG, ICON_STAR_FILLED_SVG, ICON_STAR_SVG, ICON_WIN_CLOSE_SVG, ICON_WIN_MAX_SVG,
    ICON_WIN_MIN_SVG, ICON_WIN_RESTORE_SVG, render_mono_svg, render_scriba_logo,
};
use crate::keymap::{
    CancelMode, CloseTab, CompressTarGz, CompressZip, CopySelected, CutSelected, DeletePermanent,
    ExtractSelected, FocusNextPane, FocusPathBar, GoBack, GoForward, GoParent, GridZoomIn,
    GridZoomOut, GridZoomReset, JumpBottom, JumpTop, MoveDown, MoveLeft, MoveRight, MoveUp,
    NewFile, NewFolder, NewTab, NewWindow, NextTab, OpenCommandPalette, OpenFuzzyFinder, OpenInTerminal,
    OpenProperties, OpenSelected, OpenWithModal, PageDown, PageUp, PasteHere, PinBookmark, PrevTab,
    Quit, Refresh, RenameSelected, SelectAll, SelectDown, SelectLeft, SelectRight, SelectUp,
    SetViewGraph, SetViewGrid, SetViewList, SortByKind, SortByModified, SortByName, SortBySize,
    StartFilter, ToggleFoldersFirst, ToggleGitPanel, ToggleHidden, TogglePreview, ToggleSelect,
    ToggleSidebar, ToggleSplitPane, TrashSelected,
};
use crate::state::{
    DEFAULT_GRID_ZOOM_LEVEL, GRID_ZOOM_LEVELS, GridZoomMetrics, InputMode, PaneId, PaneState,
    TabState, ViewMode, sort_spec_label,
};
use crate::theme::{HEADER_BAR_HEIGHT_PX, SIDEBAR_WIDTH_PX, TAB_BAR_HEIGHT_PX, Theme};
use crate::views::command_palette::{
    CommandPaletteState, PaletteCommandId, render_command_palette,
};
use crate::views::file_chooser::{FileChooserState, render_file_chooser_footer};
use crate::views::fuzzy_finder::{FuzzyFinderState, rank_entries, render_fuzzy_finder};
use crate::views::git_panel::{GitPanelState, GitPanelTab, render_git_panel, simple_tooltip};
use crate::views::graph_view::{GraphDragMode, build_fallback_snapshot, build_graph_layout};
use crate::views::ops_ui::{
    ContextMenuState, ContextMenuTarget, PropertiesModalState, render_auth_modal,
    render_clone_modal, render_conflict_modal, render_context_menu, render_gdrive_login_modal,
    render_github_login_modal, render_name_dialog, render_open_with_modal, render_ops_drawer,
    render_properties_modal, render_text_edit_line, render_toast, toggle_permission_bit,
};
use crate::views::pane_view::{
    DraggedEntries, compute_marquee_hits, render_pane, validate_external_drop,
    validate_internal_drop,
};
use crate::views::preview_pane::{PreviewContent, PreviewState, render_preview_pane};
use crate::views::sidebar::render_sidebar;
use crate::views::status_bar::render_status_bar;

const PAGE_STEP: usize = 24;
const WINDOW_RADIUS_PX: f32 = 12.0;
const WINDOW_SHADOW_PX: f32 = 12.0;

/// State for the "Open With..." application picker modal.
pub struct OpenWithState {
    pub uri: ScribaUri,
    pub mime: String,
    pub apps: Vec<DesktopApp>,
}

/// Target behind an active credential / LUKS passphrase prompt.
pub enum AuthModalKind {
    Gvfs(AuthRequest),
    Luks { volume_id: String },
}

/// State for the authentication / LUKS unlock modal.
pub struct AuthModalState {
    pub title: String,
    pub message: String,
    pub needs_username: bool,
    pub editing_username: bool,
    pub username_buf: String,
    pub password_buf: String,
    pub kind: AuthModalKind,
}

/// Active text field inside the Google Drive Sign-In modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GDriveLoginField {
    ClientId,
    ClientSecret,
    AccessToken,
}

/// State for the Google Drive Sign-In modal (GOA, OAuth2 PKCE + browser, or access token).
pub struct GDriveLoginModalState {
    pub client_id_buf: String,
    pub client_secret_buf: String,
    pub token_buf: String,
    pub active_field: GDriveLoginField,
    pub waiting_browser: bool,
    pub loading: bool,
    pub error: Option<String>,
}

/// State for the GitHub Sign-In modal (`gh` CLI 1-click import + PAT).
pub struct GitHubLoginModalState {
    pub token_buf: String,
    pub loading: bool,
    pub error: Option<String>,
}

/// Clone scope selected inside the GitHub Clone modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneScope {
    Full,
    Partial,
}

/// State for the GitHub Clone modal targeting a local folder.
pub struct GitHubCloneModalState {
    pub repo_full_name: String,
    pub clone_url: String,
    pub dest_buf: String,
    pub subpath: Option<String>,
    pub scope: CloneScope,
    pub cloning: bool,
    pub error: Option<String>,
}

/// Transient floating pill notification shown at the bottom of the active pane.
#[derive(Clone, Debug)]
pub struct ToastState {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    /// Original local paths of recently trashed items (enables the Undo action).
    pub undo_trash_paths: Option<Vec<String>>,
}

/// Active rubber-band (marquee) drag selection state in content-space coordinates.
#[derive(Clone, Debug)]
pub struct MarqueeSelection {
    pub pane_id: PaneId,
    pub anchor_content: (f32, f32),
    pub current_content: (f32, f32),
    pub active: bool,
    pub base_selection: HashSet<usize>,
    pub additive: bool,
}

/// Root GPUI view coordinating sidebar, multi-tab dual-pane browser, async VFS
/// streams, live directory watchers, ops queue, clipboard, thumbnails, volumes, and modals.
pub struct WorkspaceView {
    pub services: AppServices,
    pub theme: Theme,
    pub portal_appearance: PortalAppearance,
    pub focus_handle: FocusHandle,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    pub preview_state: Option<PreviewState>,
    pub preview_gen: u64,
    pub split_enabled: bool,
    pub theme_mode: ThemeMode,
    pub active_pane: PaneId,
    pub left_pane: PaneState,
    pub right_pane: PaneState,
    pub user_dirs: UserDirs,
    pub bookmarks: Vec<Bookmark>,
    pub volumes: Vec<VolumeInfo>,
    pub input_mode: InputMode,
    pub status_message: Option<String>,
    pub cut_uris: HashSet<ScribaUri>,
    pub thumbnail_cache: HashMap<ScribaUri, PathBuf>,
    pub thumbnail_inflight: HashSet<ScribaUri>,
    pub thumbnail_missing: HashSet<ScribaUri>,
    pub thumbnail_epoch: u64,
    pub op_progress: BTreeMap<OpId, OpProgress>,
    pub active_conflict: Option<ConflictRequest>,
    pub open_with_modal: Option<OpenWithState>,
    pub auth_modal: Option<AuthModalState>,
    pub fuzzy_finder: Option<FuzzyFinderState>,
    pub command_palette: Option<CommandPaletteState>,
    pub last_grid_cols: usize,
    pub grid_zoom_level: usize,
    pub menu_open: bool,
    pub sort_menu_open: bool,
    pub marquee: Option<MarqueeSelection>,
    pub toast: Option<ToastState>,
    pub toast_gen: u64,
    pub git_snapshot: Option<GitRepoSnapshot>,
    pub git_gen: u64,
    pub git_panel_visible: bool,
    pub git_panel: GitPanelState,
    pub github_status: CloudAccountStatus,
    pub github_gh_available: bool,
    pub github_active_repo: Option<GitHubRepoSummary>,
    pub github_login_modal: Option<GitHubLoginModalState>,
    pub github_clone_modal: Option<GitHubCloneModalState>,
    pub github_avatar_path: Option<PathBuf>,
    pub github_account_menu_open: bool,
    github_repo_gen: u64,
    pub gdrive_status: CloudAccountStatus,
    pub gdrive_goa_email: Option<String>,
    pub gdrive_quota: Option<DriveStorageQuota>,
    pub gdrive_login_modal: Option<GDriveLoginModalState>,
    pub context_menu: Option<ContextMenuState>,
    pub properties_modal: Option<PropertiesModalState>,
    pub properties_gen: u64,
    pub file_chooser: Option<FileChooserState>,
    pub suppress_next_pane_mouse_down: bool,
    _bookmarks_watch_task: Task<()>,
    _op_progress_task: Task<()>,
    _op_conflict_task: Task<()>,
    _volumes_watch_task: Task<()>,
    _auth_watch_task: Task<()>,
    _theme_watch_task: Task<()>,
    _window_activation_sub: Option<Subscription>,
}

struct WorkspaceRegistry {
    windows: Vec<WindowHandle<WorkspaceView>>,
    last_active: Option<WindowHandle<WorkspaceView>>,
}

impl Global for WorkspaceRegistry {}

impl WorkspaceRegistry {
    fn register(cx: &mut App, handle: WindowHandle<WorkspaceView>) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self {
                windows: Vec::new(),
                last_active: None,
            });
        }
        let reg = cx.global_mut::<Self>();
        if !reg.windows.contains(&handle) {
            reg.windows.push(handle);
        }
        reg.last_active = Some(handle);
    }

    fn mark_active(cx: &mut App, handle: WindowHandle<WorkspaceView>) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().last_active = Some(handle);
        }
    }

    fn target_window(cx: &mut App) -> Option<WindowHandle<WorkspaceView>> {
        if !cx.has_global::<Self>() {
            return None;
        }
        let mut live = Vec::new();
        let (windows, last_active) = {
            let reg = cx.global::<Self>();
            (reg.windows.clone(), reg.last_active)
        };
        let mut picked = None;
        for h in windows {
            if h.update(cx, |_, _, _| {}).is_ok() {
                if last_active == Some(h) {
                    picked = Some(h);
                }
                live.push(h);
            }
        }
        if picked.is_none() {
            picked = live.first().copied();
        }
        let reg = cx.global_mut::<Self>();
        reg.windows = live;
        reg.last_active = picked;
        picked
    }
}

fn activate_window_now(services: &AppServices, window: &mut Window, startup_id: &str) {
    if !startup_id.trim().is_empty()
        && let Some(hook) = &services.activate_window_hook
    {
        hook(window, startup_id);
    }
    window.activate_window();
}

/// Starts the app-level dispatcher for `org.freedesktop.FileManager1` and
/// single-instance `io.github.scriba.Application` commands.
pub fn start_file_manager_dispatcher(services: AppServices, cx: &mut App) {
    let rx = services.file_manager_commands.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(cmd) = rx.recv().await {
            let services = services.clone();
            cx.update(|cx| {
                handle_file_manager_command(services, cmd, cx);
            });
        }
    })
    .detach();
}

fn handle_file_manager_command(services: AppServices, cmd: FileManagerCommand, cx: &mut App) {
    match cmd {
        FileManagerCommand::OpenLocations {
            mut uris,
            startup_id,
            new_window,
        } => {
            let target = (!new_window).then(|| WorkspaceRegistry::target_window(cx)).flatten();
            if let Some(handle) = target {
                let svc = services.clone();
                let _ = handle.update(cx, |view, window, cx| {
                    for u in uris {
                        view.open_or_focus_tab(u, None, cx);
                    }
                    activate_window_now(&svc, window, &startup_id);
                    window.focus(&view.focus_handle, cx);
                    cx.notify();
                });
            } else {
                let initial = if uris.is_empty() {
                    services.interop.user_dirs().home
                } else {
                    uris.remove(0)
                };
                open_workspace_window(
                    services,
                    initial,
                    WindowLaunchOptions {
                        extra_tabs: uris,
                        initial_activation_token: (!startup_id.is_empty()).then_some(startup_id),
                        ..Default::default()
                    },
                    cx,
                );
            }
        }
        FileManagerCommand::ShowFolders { uris, startup_id } => {
            if let Some(handle) = WorkspaceRegistry::target_window(cx) {
                let svc = services.clone();
                let _ = handle.update(cx, |view, window, cx| {
                    for u in uris {
                        view.open_or_focus_tab(u, None, cx);
                    }
                    activate_window_now(&svc, window, &startup_id);
                    window.focus(&view.focus_handle, cx);
                    cx.notify();
                });
            } else {
                let mut uris = uris;
                let initial = if uris.is_empty() {
                    services.interop.user_dirs().home
                } else {
                    uris.remove(0)
                };
                open_workspace_window(
                    services,
                    initial,
                    WindowLaunchOptions {
                        extra_tabs: uris,
                        initial_activation_token: (!startup_id.is_empty()).then_some(startup_id),
                        ..Default::default()
                    },
                    cx,
                );
            }
        }
        FileManagerCommand::ShowItems { uris, startup_id } => {
            if let Some(handle) = WorkspaceRegistry::target_window(cx) {
                let svc = services.clone();
                let _ = handle.update(cx, |view, window, cx| {
                    if let Some(u) = uris.first()
                        && let Some(parent) = u.parent()
                    {
                        view.open_or_focus_tab(parent, Some(u.clone()), cx);
                        view.status_message = Some(format!(
                            "Highlighted: {}",
                            u.file_name().unwrap_or_else(|| u.display_path())
                        ));
                    }
                    activate_window_now(&svc, window, &startup_id);
                    window.focus(&view.focus_handle, cx);
                    cx.notify();
                });
            } else if let Some(u) = uris.first()
                && let Some(parent) = u.parent()
            {
                open_workspace_window(
                    services,
                    parent,
                    WindowLaunchOptions {
                        initial_activation_token: (!startup_id.is_empty()).then_some(startup_id),
                        initial_highlight_uri: Some(u.clone()),
                        ..Default::default()
                    },
                    cx,
                );
            }
        }
        FileManagerCommand::ShowItemProperties { uris, startup_id } => {
            if let Some(handle) = WorkspaceRegistry::target_window(cx) {
                let svc = services.clone();
                let _ = handle.update(cx, |view, window, cx| {
                    if let Some(u) = uris.first() {
                        if let Some(parent) = u.parent() {
                            view.open_or_focus_tab(parent, Some(u.clone()), cx);
                        }
                        view.open_properties_for_uri(u.clone(), cx);
                    }
                    activate_window_now(&svc, window, &startup_id);
                    window.focus(&view.focus_handle, cx);
                    cx.notify();
                });
            } else if let Some(u) = uris.first() {
                let initial = u.parent().unwrap_or_else(|| services.interop.user_dirs().home);
                open_workspace_window(
                    services,
                    initial,
                    WindowLaunchOptions {
                        initial_activation_token: (!startup_id.is_empty()).then_some(startup_id),
                        initial_highlight_uri: Some(u.clone()),
                        initial_properties_uri: Some(u.clone()),
                        ..Default::default()
                    },
                    cx,
                );
            }
        }
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Launch overrides used when opening an initial or secondary Scriba window.
#[derive(Clone, Debug, Default)]
pub struct WindowLaunchOptions {
    pub initial_appearance: Option<PortalAppearance>,
    pub initial_view_mode: Option<ViewMode>,
    pub initial_sort: Option<SortSpec>,
    pub initial_show_hidden: Option<bool>,
    pub extra_tabs: Vec<ScribaUri>,
    pub initial_activation_token: Option<String>,
    pub initial_highlight_uri: Option<ScribaUri>,
    pub initial_properties_uri: Option<ScribaUri>,
}

/// Opens a standalone GPUI FileChooser Picker Mode window for `org.freedesktop.impl.portal.FileChooser`.
pub fn open_file_chooser_window(
    services: AppServices,
    request: FileChooserRequest,
    result_tx: async_channel::Sender<FileChooserResponse>,
    cx: &mut App,
) {
    let initial_path = request
        .current_folder
        .clone()
        .filter(|p| p.is_dir())
        .or_else(|| {
            request
                .current_file
                .as_deref()
                .and_then(|p| p.parent())
                .filter(|p| p.is_dir())
                .map(PathBuf::from)
        });
    let initial_uri = initial_path
        .map(|p| ScribaUri::from_local_path(&p))
        .unwrap_or_else(|| services.interop.user_dirs().home);
    let title = request.title.clone();
    let bounds = Bounds::centered(None, size(px(1040.0), px(680.0)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("io.github.scriba.Scriba".into()),
            ..Default::default()
        },
        move |window, cx| {
            let options = WindowLaunchOptions::default();
            let view = cx.new(|cx| {
                let mut v =
                    WorkspaceView::new_with_options(services, initial_uri, options, cx);
                v.split_enabled = false;
                v.preview_visible = false;
                v.git_panel_visible = false;
                let directory_only = request.directory;
                v.file_chooser = Some(FileChooserState::new(request, result_tx));
                if directory_only {
                    v.left_pane.tab_mut().graph.include_files = false;
                    if v.left_pane.tab().view_mode == ViewMode::Graph {
                        v.refresh_graph_for_pane(PaneId::Left, cx);
                    }
                }
                v
            });
            window.focus(&view.read(cx).focus_handle(cx), cx);
            view
        },
    );
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(err) = opened.await {
            eprintln!("scriba: failed to open file chooser window: {err}");
        }
        let _ = cx;
    })
    .detach();
}

/// Opens a new top-level Scriba workspace window sharing the injected backend services.
pub fn open_workspace_window(
    services: AppServices,
    initial_uri: ScribaUri,
    options: WindowLaunchOptions,
    cx: &mut App,
) {
    let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
    let services_for_activate = services.clone();
    let activation_token = options.initial_activation_token.clone();
    let opened = cx.open_window(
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
            let view =
                cx.new(|cx| WorkspaceView::new_with_options(services, initial_uri, options, cx));
            let handle: WindowHandle<WorkspaceView> = window.window_handle().downcast().expect("workspace handle");
            WorkspaceRegistry::register(cx, handle);
            let sub = view.update(cx, |_v, cx| {
                cx.observe_window_activation(window, move |_this, window, cx| {
                    if window.is_window_active() {
                        WorkspaceRegistry::mark_active(cx, handle);
                    }
                })
            });
            view.update(cx, |v, _cx| {
                v._window_activation_sub = Some(sub);
            });
            if let Some(tok) = activation_token.as_deref() {
                activate_window_now(&services_for_activate, window, tok);
            }
            window.focus(&view.read(cx).focus_handle(cx), cx);
            view
        },
    );
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(err) = opened.await {
            eprintln!("scriba: failed to open workspace window: {err}");
        }
        let _ = cx;
    })
    .detach();
}

impl WorkspaceView {
    pub fn new(services: AppServices, initial_uri: ScribaUri, cx: &mut Context<Self>) -> Self {
        Self::new_with_options(services, initial_uri, WindowLaunchOptions::default(), cx)
    }

    pub fn new_with_options(
        services: AppServices,
        initial_uri: ScribaUri,
        options: WindowLaunchOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        let user_dirs = services.interop.user_dirs();
        let bookmarks = services.interop.read_bookmarks().unwrap_or_default();
        let bookmarks_rx = services.interop.watch_bookmarks();
        let progress_rx = services.ops.subscribe_progress();
        let conflict_rx = services.ops.subscribe_conflicts();

        let bookmarks_watch_task =
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(updated) = bookmarks_rx.recv().await {
                    let ok = this.update(cx, |view, cx| {
                        view.bookmarks = updated;
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            });

        let op_progress_task =
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(prog) = progress_rx.recv().await {
                    let ok = this.update(cx, |view, cx| {
                        match prog.state {
                            OpState::Completed => {
                                view.op_progress.remove(&prog.op_id);
                                let active = view.active_pane;
                                if let Some(result_uri) = prog.result_uri {
                                    let parent = result_uri.parent();
                                    let target_panes = if view.split_enabled {
                                        vec![active, active.other()]
                                    } else {
                                        vec![active]
                                    };
                                    for p in target_panes {
                                        if parent.as_ref() == Some(&view.pane_state(p).tab().uri) {
                                            view.pane_state_mut(p).pending_highlight_uri =
                                                Some(result_uri.clone());
                                        }
                                    }
                                }
                                view.refresh_pane(active, cx);
                                if view.split_enabled {
                                    view.refresh_pane(active.other(), cx);
                                }
                                if let Some(name) = prog.label.strip_prefix("Extract ") {
                                    view.show_toast(
                                        format!("Extracted {name}"),
                                        false,
                                        None,
                                        Duration::from_secs(3),
                                        cx,
                                    );
                                } else if prog.label.starts_with("Copy ")
                                    || prog.label.starts_with("Move ")
                                    || prog.label.starts_with("Compress ")
                                {
                                    view.show_toast(
                                        format!("Finished: {}", prog.label),
                                        false,
                                        None,
                                        Duration::from_secs(3),
                                        cx,
                                    );
                                }
                            }
                            OpState::Cancelled => {
                                view.op_progress.remove(&prog.op_id);
                            }
                            OpState::Failed(err) => {
                                view.op_progress.remove(&prog.op_id);
                                view.show_toast(
                                    format!("Operation failed: {err}"),
                                    true,
                                    None,
                                    Duration::from_secs(5),
                                    cx,
                                );
                            }
                            _ => {
                                view.op_progress.insert(prog.op_id, prog);
                            }
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            });

        let op_conflict_task =
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                while let Ok(req) = conflict_rx.recv().await {
                    let ok = this.update(cx, |view, cx| {
                        view.active_conflict = Some(req);
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            });

        let volumes_svc = services.volumes.clone();
        let volume_events = services.volumes.subscribe_events();
        let volumes_watch_task =
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                if let Ok(initial) = volumes_svc.list_volumes().await {
                    let _ = this.update(cx, |view, cx| {
                        view.volumes = initial;
                        cx.notify();
                    });
                }
                while let Ok(_ev) = volume_events.recv().await {
                    if let Ok(updated) = volumes_svc.list_volumes().await {
                        let ok = this.update(cx, |view, cx| {
                            view.volumes = updated;
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

        let auth_rx = services.auth_requests.clone();
        let auth_watch_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Ok(req) = auth_rx.recv().await {
                let ok = this.update(cx, |view, cx| {
                    let needs_username =
                        req.prompt.kind == AuthPromptKind::UsernameAndPassword;
                    view.auth_modal = Some(AuthModalState {
                        title: req.prompt.title.clone(),
                        message: req.prompt.message.clone(),
                        needs_username,
                        editing_username: needs_username && req.prompt.default_user.is_none(),
                        username_buf: req.prompt.default_user.clone().unwrap_or_default(),
                        password_buf: String::new(),
                        kind: AuthModalKind::Gvfs(req),
                    });
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        let (latest_appearance, theme_rx) = services.theme_events.subscribe();
        let portal_appearance = options.initial_appearance.unwrap_or(latest_appearance);

        let theme_watch_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Ok(appearance) = theme_rx.recv().await {
                let ok = this.update(cx, |view, cx| {
                    if view.portal_appearance != appearance {
                        view.portal_appearance = appearance;
                        view.apply_active_theme();
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        let cfg = ScribaConfig::load();
        let initial_theme = resolve_theme(cfg.theme_mode, portal_appearance);
        let initial_sort = options.initial_sort.unwrap_or_else(|| cfg.sort_spec());
        let initial_view: ViewMode = options
            .initial_view_mode
            .unwrap_or_else(|| cfg.default_view.into());
        let initial_show_hidden = options.initial_show_hidden.unwrap_or(cfg.show_hidden);
        let mut left_pane = PaneState::new(PaneId::Left, initial_uri.clone());
        left_pane.tab_mut().model.filter.show_hidden = initial_show_hidden;
        left_pane.tab_mut().model.sort = initial_sort;
        left_pane.tab_mut().view_mode = initial_view;
        for extra_uri in options.extra_tabs {
            let mut tab = TabState::new(extra_uri);
            tab.model.filter.show_hidden = initial_show_hidden;
            tab.model.sort = initial_sort;
            tab.view_mode = initial_view;
            left_pane.tabs.push(tab);
        }
        let mut right_pane = PaneState::new(PaneId::Right, initial_uri.clone());
        right_pane.tab_mut().model.filter.show_hidden = initial_show_hidden;
        right_pane.tab_mut().model.sort = initial_sort;
        right_pane.tab_mut().view_mode = initial_view;

        let mut view = Self {
            services,
            theme: initial_theme,
            portal_appearance,
            focus_handle: cx.focus_handle(),
            sidebar_visible: cfg.sidebar_visible,
            preview_visible: cfg.preview_visible,
            preview_state: None,
            preview_gen: 0,
            split_enabled: false,
            theme_mode: cfg.theme_mode,
            active_pane: PaneId::Left,
            left_pane,
            right_pane,
            user_dirs,
            bookmarks,
            volumes: Vec::new(),
            input_mode: InputMode::None,
            status_message: None,
            cut_uris: HashSet::new(),
            thumbnail_cache: HashMap::new(),
            thumbnail_inflight: HashSet::new(),
            thumbnail_missing: HashSet::new(),
            thumbnail_epoch: next_thumbnail_epoch(),
            op_progress: BTreeMap::new(),
            active_conflict: None,
            open_with_modal: None,
            auth_modal: None,
            fuzzy_finder: None,
            command_palette: None,
            last_grid_cols: 6,
            grid_zoom_level: DEFAULT_GRID_ZOOM_LEVEL,
            menu_open: false,
            sort_menu_open: false,
            marquee: None,
            toast: None,
            toast_gen: 0,
            git_snapshot: None,
            git_gen: 0,
            git_panel_visible: false,
            git_panel: GitPanelState::default(),
            github_status: CloudAccountStatus::SignedOut,
            github_gh_available: false,
            github_active_repo: None,
            github_login_modal: None,
            github_clone_modal: None,
            github_avatar_path: None,
            github_account_menu_open: false,
            github_repo_gen: 0,
            gdrive_status: CloudAccountStatus::SignedOut,
            gdrive_goa_email: None,
            gdrive_quota: None,
            gdrive_login_modal: None,
            context_menu: None,
            properties_modal: None,
            properties_gen: 0,
            file_chooser: None,
            suppress_next_pane_mouse_down: false,
            _bookmarks_watch_task: bookmarks_watch_task,
            _op_progress_task: op_progress_task,
            _op_conflict_task: op_conflict_task,
            _volumes_watch_task: volumes_watch_task,
            _auth_watch_task: auth_watch_task,
            _theme_watch_task: theme_watch_task,
            _window_activation_sub: None,
        };

        if let Some(hl) = options.initial_highlight_uri {
            view.pane_state_mut(PaneId::Left).pending_highlight_uri = Some(hl);
        }
        view.navigate_pane(PaneId::Left, initial_uri, false, cx);
        if let Some(prop_uri) = options.initial_properties_uri {
            view.open_properties_for_uri(prop_uri, cx);
        }

        let gh = view.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let status = gh.restore_session().await;
            let gh_avail = gh.has_gh_cli_session().await;
            let _ = this.update(cx, |view, cx| {
                let signed_in = status.is_signed_in();
                view.github_status = status;
                view.github_gh_available = gh_avail;
                if signed_in {
                    view.refresh_github_avatar(cx);
                }
                if view.active_pane_state().tab().uri.scheme() == "github" && signed_in {
                    let pane = view.active_pane;
                    view.refresh_pane(pane, cx);
                }
                cx.notify();
            });
        })
        .detach();

        let gd = view.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let status = gd.restore_session().await;
            let goa_email = gd.has_goa_account().await;
            let quota = if status.is_signed_in() {
                gd.storage_quota().await
            } else {
                None
            };
            let _ = this.update(cx, |view, cx| {
                let signed_in = status.is_signed_in();
                view.gdrive_status = status;
                view.gdrive_goa_email = goa_email;
                view.gdrive_quota = quota;
                if view.active_pane_state().tab().uri.scheme() == "gdrive" && signed_in {
                    let pane = view.active_pane;
                    view.refresh_pane(pane, cx);
                }
                cx.notify();
            });
        })
        .detach();

        view
    }

    /// Reuses an existing tab matching `uri` on the active pane or opens a new tab for it.
    pub fn open_or_focus_tab(
        &mut self,
        uri: ScribaUri,
        highlight: Option<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        let pane_id = self.active_pane;
        let (existing_ix, sort, show_hidden, view_mode) = {
            let pane = self.pane_state(pane_id);
            let existing = pane.tabs.iter().position(|t| t.uri == uri);
            let tab = pane.tab();
            (
                existing,
                tab.model.sort,
                tab.model.filter.show_hidden,
                tab.view_mode,
            )
        };
        if let Some(ix) = existing_ix {
            let pane = self.pane_state_mut(pane_id);
            pane.active_tab = ix;
            if let Some(hl) = highlight {
                pane.pending_highlight_uri = Some(hl);
            }
            self.navigate_pane(pane_id, uri, false, cx);
        } else {
            let pane = self.pane_state_mut(pane_id);
            let mut tab = TabState::new(uri.clone());
            tab.model.sort = sort;
            tab.model.filter.show_hidden = show_hidden;
            tab.view_mode = view_mode;
            pane.tabs.push(tab);
            pane.active_tab = pane.tabs.len() - 1;
            if let Some(hl) = highlight {
                pane.pending_highlight_uri = Some(hl);
            }
            self.navigate_pane(pane_id, uri, false, cx);
        }
    }

    pub fn cancel_file_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fc) = &mut self.file_chooser {
            fc.finish(FileChooserResponse::cancelled());
        }
        window.remove_window();
        cx.notify();
    }

    pub fn set_file_chooser_filter(
        &mut self,
        filter_ix: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if let Some(fc) = &mut self.file_chooser {
            fc.active_filter_ix = filter_ix;
            fc.filter_menu_open = false;
        }
        let pane_id = self.active_pane;
        self.schedule_sort(pane_id, None, cx);
    }

    pub fn on_file_chooser_entry_activate(
        &mut self,
        entry_uri: ScribaUri,
        cx: &mut Context<Self>,
    ) {
        let Some(fc) = &mut self.file_chooser else {
            return;
        };
        if fc.request.kind == FileChooserKind::SaveFile
            && let Some(name) = entry_uri.file_name()
        {
            fc.filename_buf = name;
            fc.confirm_overwrite = None;
            fc.error_message = None;
            cx.notify();
        }
    }

    pub fn confirm_file_chooser_overwrite(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .file_chooser
            .as_mut()
            .and_then(|fc| fc.confirm_overwrite.take());
        if let Some(path) = target
            && let Some(fc) = &mut self.file_chooser
        {
            let uri = ScribaUri::from_local_path(&path).as_str().to_string();
            let resp = fc.build_response(vec![uri]);
            fc.finish(resp);
            window.remove_window();
            cx.notify();
        }
    }

    pub fn confirm_file_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, directory, multiple)) = self
            .file_chooser
            .as_ref()
            .map(|fc| (fc.request.kind, fc.request.directory, fc.request.multiple))
        else {
            return;
        };
        let cur_uri = self.active_pane_state().tab().uri.clone();
        let cur_local = cur_uri
            .to_local_path()
            .or_else(|| self.services.interop.resolve_fuse_path(&cur_uri));

        match kind {
            FileChooserKind::OpenFile if directory => {
                let mut uris = Vec::new();
                for entry in self.active_selected_entries() {
                    if entry.is_dir_like()
                        && let Some(p) = entry
                            .uri
                            .to_local_path()
                            .or_else(|| self.services.interop.resolve_fuse_path(&entry.uri))
                    {
                        uris.push(ScribaUri::from_local_path(&p).as_str().to_string());
                        if !multiple {
                            break;
                        }
                    }
                }
                if uris.is_empty()
                    && let Some(dir_path) = cur_local
                {
                    uris.push(ScribaUri::from_local_path(&dir_path).as_str().to_string());
                }
                if uris.is_empty() {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.error_message = Some("Choose a local or mounted folder".into());
                    }
                    cx.notify();
                    return;
                }
                if let Some(fc) = &mut self.file_chooser {
                    let resp = fc.build_response(uris);
                    fc.finish(resp);
                }
                window.remove_window();
            }
            FileChooserKind::OpenFile => {
                let selected = self.active_selected_entries();
                if selected.len() == 1 && selected[0].is_dir_like() {
                    let dir_uri = selected[0].uri.clone();
                    let pane_id = self.active_pane;
                    self.navigate_pane(pane_id, dir_uri, true, cx);
                    return;
                }
                let mut uris = Vec::new();
                for entry in selected {
                    if !entry.is_dir_like()
                        && let Some(p) = entry
                            .uri
                            .to_local_path()
                            .or_else(|| self.services.interop.resolve_fuse_path(&entry.uri))
                    {
                        uris.push(ScribaUri::from_local_path(&p).as_str().to_string());
                        if !multiple {
                            break;
                        }
                    }
                }
                if uris.is_empty() {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.error_message = Some("Select one or more local files".into());
                    }
                    cx.notify();
                    return;
                }
                if let Some(fc) = &mut self.file_chooser {
                    let resp = fc.build_response(uris);
                    fc.finish(resp);
                }
                window.remove_window();
            }
            FileChooserKind::SaveFile => {
                let Some(dir_path) = cur_local else {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.error_message = Some("Save into a local or mounted folder".into());
                    }
                    cx.notify();
                    return;
                };
                let target = match self
                    .file_chooser
                    .as_ref()
                    .expect("checked above")
                    .resolve_save_target(&dir_path)
                {
                    Ok(p) => p,
                    Err(msg) => {
                        if let Some(fc) = &mut self.file_chooser {
                            fc.error_message = Some(msg);
                        }
                        cx.notify();
                        return;
                    }
                };
                if target.exists() {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.error_message = None;
                        fc.confirm_overwrite = Some(target);
                    }
                    cx.notify();
                    return;
                }
                if let Some(fc) = &mut self.file_chooser {
                    let uri = ScribaUri::from_local_path(&target).as_str().to_string();
                    let resp = fc.build_response(vec![uri]);
                    fc.finish(resp);
                }
                window.remove_window();
            }
            FileChooserKind::SaveFiles => {
                let Some(dir_path) = cur_local else {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.error_message = Some("Choose a local or mounted folder".into());
                    }
                    cx.notify();
                    return;
                };
                let targets = self
                    .file_chooser
                    .as_ref()
                    .expect("checked above")
                    .resolve_save_files_targets(&dir_path);
                let uris: Vec<String> = targets
                    .iter()
                    .map(|p| ScribaUri::from_local_path(p).as_str().to_string())
                    .collect();
                if let Some(fc) = &mut self.file_chooser {
                    let resp = fc.build_response(uris);
                    fc.finish(resp);
                }
                window.remove_window();
            }
        }
    }

    pub fn pane_state(&self, id: PaneId) -> &PaneState {
        match id {
            PaneId::Left => &self.left_pane,
            PaneId::Right => &self.right_pane,
        }
    }

    pub fn pane_state_mut(&mut self, id: PaneId) -> &mut PaneState {
        match id {
            PaneId::Left => &mut self.left_pane,
            PaneId::Right => &mut self.right_pane,
        }
    }

    pub fn active_pane_state(&self) -> &PaneState {
        self.pane_state(self.active_pane)
    }

    pub fn refresh_volumes(&mut self, cx: &mut Context<Self>) {
        let volumes_svc = self.services.volumes.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Ok(list) = volumes_svc.list_volumes().await {
                let _ = this.update(cx, |view, cx| {
                    view.volumes = list;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn mount_and_open_volume(&mut self, vol_id: String, cx: &mut Context<Self>) {
        let volumes_svc = self.services.volumes.clone();
        let pane = self.active_pane;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = volumes_svc.mount(&vol_id).await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(uri) => {
                        view.refresh_volumes(cx);
                        view.navigate_pane(pane, uri, true, cx);
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Mount failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn navigate_away_from_volume(&mut self, mount_uri: &ScribaUri, cx: &mut Context<Self>) {
        let home = self.user_dirs.home.clone();
        let mount_path = mount_uri.to_local_path();
        for pane_id in [PaneId::Left, PaneId::Right] {
            let tab_uri = self.pane_state(pane_id).tab().uri.clone();
            let inside = if let (Some(mp), Some(tp)) = (&mount_path, tab_uri.to_local_path()) {
                tp.starts_with(mp)
            } else {
                tab_uri == *mount_uri
                    || tab_uri
                        .as_str()
                        .starts_with(&format!("{}/", mount_uri.as_str().trim_end_matches('/')))
            };
            if inside {
                self.navigate_pane(pane_id, home.clone(), true, cx);
            }
        }
    }

    pub fn unmount_volume(&mut self, vol_id: String, cx: &mut Context<Self>) {
        let mount_uri = self
            .volumes
            .iter()
            .find(|v| v.id == vol_id)
            .and_then(|v| v.mount_uri.clone());
        let volumes_svc = self.services.volumes.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = volumes_svc.unmount(&vol_id).await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(()) => {
                        if let Some(ref mu) = mount_uri {
                            view.navigate_away_from_volume(mu, cx);
                        }
                        view.show_toast(
                            "Unmounted volume",
                            false,
                            None,
                            Duration::from_secs(3),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Unmount failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                view.refresh_volumes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn eject_volume(&mut self, vol_id: String, cx: &mut Context<Self>) {
        let mount_uri = self
            .volumes
            .iter()
            .find(|v| v.id == vol_id)
            .and_then(|v| v.mount_uri.clone());
        let volumes_svc = self.services.volumes.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = volumes_svc.eject(&vol_id).await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(()) => {
                        if let Some(ref mu) = mount_uri {
                            view.navigate_away_from_volume(mu, cx);
                        }
                        view.show_toast(
                            "Safely ejected drive",
                            false,
                            None,
                            Duration::from_secs(3),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Eject failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                view.refresh_volumes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_luks_unlock(&mut self, vol_id: String, label: String, cx: &mut Context<Self>) {
        self.auth_modal = Some(AuthModalState {
            title: format!("Unlock {label}"),
            message: "Enter passphrase for encrypted LUKS volume:".into(),
            needs_username: false,
            editing_username: false,
            username_buf: String::new(),
            password_buf: String::new(),
            kind: AuthModalKind::Luks { volume_id: vol_id },
        });
        cx.notify();
    }

    pub fn submit_auth_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.auth_modal.take() else {
            return;
        };
        match modal.kind {
            AuthModalKind::Gvfs(req) => {
                let _ = req.reply.try_send(AuthResponse::Credentials {
                    username: (!modal.username_buf.is_empty()).then_some(modal.username_buf),
                    domain: None,
                    password: modal.password_buf,
                    save_in_keyring: false,
                });
                cx.notify();
            }
            AuthModalKind::Luks { volume_id } => {
                let volumes_svc = self.services.volumes.clone();
                let pass = modal.password_buf;
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let res = volumes_svc.unlock_luks(&volume_id, &pass).await;
                    let _ = this.update(cx, |view, cx| {
                        view.status_message = match res {
                            Ok(()) => Some("LUKS volume unlocked".into()),
                            Err(err) => Some(format!("Unlock failed: {err}")),
                        };
                        view.refresh_volumes(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    pub fn cancel_auth_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(modal) = self.auth_modal.take()
            && let AuthModalKind::Gvfs(req) = modal.kind
        {
            let _ = req.reply.try_send(AuthResponse::Cancelled);
        }
        cx.notify();
    }

    pub fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        if !self.preview_visible {
            return;
        }
        let tab = self.active_pane_state().tab();
        let entry = if tab.view_mode == ViewMode::Graph {
            tab.graph
                .selected
                .and_then(|idx| tab.graph.nodes.get(idx))
                .map(|n| n.entry.clone())
        } else {
            tab.model.selected_entry().cloned()
        };
        self.refresh_preview_for_entry(entry, cx);
    }

    pub fn refresh_preview_for_entry(
        &mut self,
        entry: Option<VfsEntry>,
        cx: &mut Context<Self>,
    ) {
        if !self.preview_visible {
            return;
        }
        let Some(entry) = entry else {
            self.preview_state = None;
            return;
        };
        self.preview_gen = self.preview_gen.wrapping_add(1);
        let gen_id = self.preview_gen;
        let uri = entry.uri.clone();
        let is_dir = entry.is_dir_like();
        let vfs = self.services.vfs.clone();
        let interop = self.services.interop.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mime = interop.detect_mime(&uri).await.ok();
            let content = if is_dir {
                PreviewContent::Directory
            } else if mime.as_deref().is_some_and(|m| m.starts_with("image/"))
                && let Some(local) = uri.to_local_path()
            {
                PreviewContent::Image(local)
            } else {
                match vfs.read_preview(&uri, 64 * 1024).await {
                    Ok(bytes) => {
                        if bytes.contains(&0) {
                            PreviewContent::Binary
                        } else {
                            match String::from_utf8(bytes) {
                                Ok(text) => PreviewContent::Text(text),
                                Err(err)
                                    if err.utf8_error().error_len().is_none()
                                        && err.utf8_error().valid_up_to() > 0 =>
                                {
                                    // Multi-byte UTF-8 char split at the 64 KiB boundary.
                                    let valid = err.utf8_error().valid_up_to();
                                    let raw = err.into_bytes();
                                    PreviewContent::Text(
                                        String::from_utf8_lossy(&raw[..valid]).into_owned(),
                                    )
                                }
                                Err(_) => PreviewContent::Binary,
                            }
                        }
                    }
                    Err(_) => PreviewContent::Binary,
                }
            };
            let _ = this.update(cx, |view, cx| {
                if view.preview_gen == gen_id {
                    view.preview_state = Some(PreviewState { uri, mime, content });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn update_fuzzy_results(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.fuzzy_finder else {
            return;
        };
        state.search_gen = state.search_gen.wrapping_add(1);
        let gen_id = state.search_gen;
        let query = state.query.clone();
        let tab = self.active_pane_state().tab();
        let entries = tab.model.entries.clone();
        let show_hidden = tab.model.filter.show_hidden;
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let matches = bg
                .spawn(async move {
                    let include_hidden = show_hidden || query.trim().starts_with('.');
                    if include_hidden {
                        rank_entries(&entries, &query, 50)
                    } else {
                        let visible: Vec<VfsEntry> = entries
                            .iter()
                            .filter(|e| !e.is_hidden)
                            .cloned()
                            .collect();
                        rank_entries(&visible, &query, 50)
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(st) = &mut view.fuzzy_finder
                    && st.search_gen == gen_id
                {
                    st.matches = matches;
                    st.selected = 0;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn accept_fuzzy_match(&mut self, uri: ScribaUri, is_dir: bool, cx: &mut Context<Self>) {
        self.fuzzy_finder = None;
        let pane = self.active_pane;
        let found = {
            let model = &self.pane_state(pane).tab().model;
            model
                .entries
                .iter()
                .chain(model.search_entries.iter())
                .find(|e| e.uri == uri)
                .cloned()
        };
        if let Some(entry) = found {
            self.open_entry(pane, entry, cx);
        } else if is_dir {
            self.navigate_pane(pane, uri, true, cx);
        } else {
            self.pane_state_mut(pane).tab_mut().model.select_uri(&uri);
            self.refresh_preview(cx);
            cx.notify();
        }
    }

    fn apply_active_theme(&mut self) {
        self.theme = resolve_theme(self.theme_mode, self.portal_appearance);
    }

    pub fn set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        self.apply_active_theme();
        let mut cfg = ScribaConfig::load();
        cfg.theme_mode = mode;
        let _ = cfg.save();
        cx.notify();
    }

    pub fn run_palette_command(
        &mut self,
        cmd: PaletteCommandId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            PaletteCommandId::FuzzyFinder => self.on_open_fuzzy_finder(&OpenFuzzyFinder, w, cx),
            PaletteCommandId::ToggleSplit => self.on_toggle_split(&ToggleSplitPane, w, cx),
            PaletteCommandId::ToggleSidebar => self.on_toggle_sidebar(&ToggleSidebar, w, cx),
            PaletteCommandId::TogglePreview => self.on_toggle_preview(&TogglePreview, w, cx),
            PaletteCommandId::ToggleGitPanel => self.on_toggle_git_panel(&ToggleGitPanel, w, cx),
            PaletteCommandId::ToggleHidden => self.on_toggle_hidden(&ToggleHidden, w, cx),
            PaletteCommandId::ToggleTheme => {
                if self.theme.is_dark {
                    self.set_theme(ThemeMode::PureLight, cx);
                } else {
                    self.set_theme(ThemeMode::CarbonDark, cx);
                }
            }
            PaletteCommandId::ThemeAuto => self.set_theme(ThemeMode::Auto, cx),
            PaletteCommandId::ThemeCarbonDark => self.set_theme(ThemeMode::CarbonDark, cx),
            PaletteCommandId::ThemeSlateDark => self.set_theme(ThemeMode::SlateDark, cx),
            PaletteCommandId::ThemePureLight => self.set_theme(ThemeMode::PureLight, cx),
            PaletteCommandId::ThemePaperLight => self.set_theme(ThemeMode::PaperLight, cx),
            PaletteCommandId::ViewList => self.on_set_view_list(&SetViewList, w, cx),
            PaletteCommandId::ViewGrid => self.on_set_view_grid(&SetViewGrid, w, cx),
            PaletteCommandId::ViewGraph => self.on_set_view_graph(&SetViewGraph, w, cx),
            PaletteCommandId::GridZoomIn => self.on_grid_zoom_in(&GridZoomIn, w, cx),
            PaletteCommandId::GridZoomOut => self.on_grid_zoom_out(&GridZoomOut, w, cx),
            PaletteCommandId::GridZoomReset => self.on_grid_zoom_reset(&GridZoomReset, w, cx),
            PaletteCommandId::NewWindow => self.on_new_window(&NewWindow, w, cx),
            PaletteCommandId::NewTab => self.on_new_tab(&NewTab, w, cx),
            PaletteCommandId::CloseTab => self.on_close_tab(&CloseTab, w, cx),
            PaletteCommandId::NewFolder => self.on_new_folder(&NewFolder, w, cx),
            PaletteCommandId::NewFile => self.on_new_file(&NewFile, w, cx),
            PaletteCommandId::OpenInTerminal => self.on_open_in_terminal(&OpenInTerminal, w, cx),
            PaletteCommandId::CompressZip => self.on_compress_zip(&CompressZip, w, cx),
            PaletteCommandId::CompressTarGz => self.on_compress_tar_gz(&CompressTarGz, w, cx),
            PaletteCommandId::OpenProperties => self.on_open_properties(&OpenProperties, w, cx),
            PaletteCommandId::Rename => self.on_rename_selected(&RenameSelected, w, cx),
            PaletteCommandId::Copy => self.on_copy_selected(&CopySelected, w, cx),
            PaletteCommandId::Cut => self.on_cut_selected(&CutSelected, w, cx),
            PaletteCommandId::Paste => self.on_paste_here(&PasteHere, w, cx),
            PaletteCommandId::Trash => self.on_trash_selected(&TrashSelected, w, cx),
            PaletteCommandId::Extract => self.on_extract_selected(&ExtractSelected, w, cx),
            PaletteCommandId::OpenWith => self.on_open_with_modal(&OpenWithModal, w, cx),
            PaletteCommandId::PinBookmark => self.on_pin_bookmark(&PinBookmark, w, cx),
            PaletteCommandId::OpenTrash => {
                if let Ok(u) = ScribaUri::parse("trash:///") {
                    let pane = self.active_pane;
                    self.navigate_pane(pane, u, true, cx);
                }
            }
            PaletteCommandId::OpenGitHub => self.open_github(cx),
            PaletteCommandId::GitHubSignIn => self.open_github_login_modal(cx),
            PaletteCommandId::OpenGoogleDrive => self.open_gdrive(cx),
            PaletteCommandId::GoogleDriveSignIn => self.open_gdrive_login_modal(cx),
            PaletteCommandId::SortNameAsc => {
                self.set_sort_spec(self.active_pane, SortField::Name, SortDirection::Ascending, cx)
            }
            PaletteCommandId::SortNameDesc => {
                self.set_sort_spec(self.active_pane, SortField::Name, SortDirection::Descending, cx)
            }
            PaletteCommandId::SortModifiedDesc => self.set_sort_spec(
                self.active_pane,
                SortField::Modified,
                SortDirection::Descending,
                cx,
            ),
            PaletteCommandId::SortModifiedAsc => self.set_sort_spec(
                self.active_pane,
                SortField::Modified,
                SortDirection::Ascending,
                cx,
            ),
            PaletteCommandId::SortSize => self.on_sort_by_size(&SortBySize, w, cx),
            PaletteCommandId::SortType => self.on_sort_by_kind(&SortByKind, w, cx),
            PaletteCommandId::ToggleFoldersFirst => {
                self.on_toggle_folders_first(&ToggleFoldersFirst, w, cx)
            }
            PaletteCommandId::Refresh => self.on_refresh(&Refresh, w, cx),
        }
    }

    pub fn refresh_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let uri = self.pane_state(pane_id).tab().uri.clone();
        self.navigate_pane(pane_id, uri, false, cx);
    }

    pub fn grid_columns(&self) -> usize {
        self.last_grid_cols.max(2)
    }

    pub fn grid_zoom(&self) -> GridZoomMetrics {
        GRID_ZOOM_LEVELS
            .get(self.grid_zoom_level)
            .copied()
            .unwrap_or(GRID_ZOOM_LEVELS[DEFAULT_GRID_ZOOM_LEVEL])
    }

    pub fn adjust_grid_zoom(&mut self, delta: isize, cx: &mut Context<Self>) {
        let max_ix = (GRID_ZOOM_LEVELS.len() - 1) as isize;
        let next = (self.grid_zoom_level as isize + delta).clamp(0, max_ix) as usize;
        if next != self.grid_zoom_level {
            self.grid_zoom_level = next;
            let pct = self.grid_zoom().percent;
            self.status_message = Some(format!("Grid zoom: {pct}%"));
            cx.notify();
        }
    }

    pub fn reset_grid_zoom(&mut self, cx: &mut Context<Self>) {
        self.grid_zoom_level = DEFAULT_GRID_ZOOM_LEVEL;
        self.status_message = Some("Grid zoom: 100%".into());
        cx.notify();
    }

    /// Requests a shared Freedesktop thumbnail asynchronously for a grid tile.
    pub fn ensure_thumbnail(&mut self, entry: &VfsEntry, cx: &mut Context<Self>) {
        if self.thumbnail_inflight.contains(&entry.uri)
            || self.thumbnail_cache.contains_key(&entry.uri)
            || self.thumbnail_missing.contains(&entry.uri)
        {
            return;
        }
        let uri = entry.uri.clone();
        let mtime = entry
            .modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let epoch = self.thumbnail_epoch;
        self.thumbnail_inflight.insert(uri.clone());

        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop
                .request_thumbnail(&uri, mtime, ThumbnailSize::Large, epoch)
                .await;
            let _ = this.update(cx, |view, cx| {
                view.thumbnail_inflight.remove(&uri);
                match res {
                    Ok(Some(path)) => {
                        view.thumbnail_cache.insert(uri, path);
                        cx.notify();
                    }
                    Ok(None) | Err(_) => {
                        if view.thumbnail_epoch == epoch {
                            view.thumbnail_missing.insert(uri);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Clears `InputMode::PathEdit` if active, returning `true` if state changed.
    pub fn clear_path_edit(&mut self) -> bool {
        if matches!(self.input_mode, InputMode::PathEdit { .. }) {
            self.input_mode = InputMode::None;
            true
        } else {
            false
        }
    }

    /// Dismisses transient text inputs/menus (PathEdit, Git commit/branch inputs, app menu)
    /// without clearing active type-ahead filtering.
    pub fn dismiss_transient_inputs(&mut self) -> bool {
        let mut changed = self.clear_path_edit();
        if self.git_panel.editing_commit {
            self.git_panel.editing_commit = false;
            changed = true;
        }
        if self.git_panel.branch_picker_open {
            self.git_panel.branch_picker_open = false;
            self.git_panel.branch_query.clear();
            changed = true;
        }
        if self.menu_open {
            self.menu_open = false;
            changed = true;
        }
        if self.sort_menu_open {
            self.sort_menu_open = false;
            changed = true;
        }
        if self.github_account_menu_open {
            self.github_account_menu_open = false;
            changed = true;
        }
        if self.context_menu.is_some() {
            self.context_menu = None;
            changed = true;
        }
        if let Some(fc) = &mut self.file_chooser
            && fc.filter_menu_open
        {
            fc.filter_menu_open = false;
            changed = true;
        }
        changed
    }

    /// Begins a potential rubber-band drag selection from an empty pane click.
    pub fn begin_marquee(
        &mut self,
        pane_id: PaneId,
        window_pos: gpui::Point<gpui::Pixels>,
        additive: bool,
    ) {
        let (bounds, scroll_y) = {
            let tab = self.pane_state(pane_id).tab();
            let st = tab.scroll_handle.0.borrow();
            (
                st.base_handle.bounds(),
                (-f32::from(st.base_handle.offset().y)).max(0.0),
            )
        };
        let vw = f32::from(bounds.size.width);
        let vh = f32::from(bounds.size.height);
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let cx_pos = (f32::from(window_pos.x) - f32::from(bounds.origin.x)).clamp(0.0, vw);
        let cy_pos = (f32::from(window_pos.y) - f32::from(bounds.origin.y)).max(0.0) + scroll_y;
        let base_selection = if additive {
            self.pane_state(pane_id).tab().model.selected_rows.clone()
        } else {
            HashSet::new()
        };
        self.marquee = Some(MarqueeSelection {
            pane_id,
            anchor_content: (cx_pos, cy_pos),
            current_content: (cx_pos, cy_pos),
            active: false,
            base_selection,
            additive,
        });
    }

    /// Updates an active rubber-band drag selection on mouse move, auto-scrolling near edges.
    pub fn update_marquee(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(pane_id) = self.marquee.as_ref().map(|m| m.pane_id) else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish_marquee(cx);
            return;
        }

        let (bounds, scroll_y) = {
            let tab = self.pane_state(pane_id).tab();
            let st = tab.scroll_handle.0.borrow();
            let bounds = st.base_handle.bounds();
            let vh = f32::from(bounds.size.height);
            let local_y = f32::from(ev.position.y) - f32::from(bounds.origin.y);
            let max_y = f32::from(st.base_handle.max_offset().y).max(0.0);
            let mut offset = st.base_handle.offset();
            if max_y > 0.0 {
                let edge_zone = 24.0;
                if local_y < edge_zone {
                    let step = ((edge_zone - local_y) * 0.6).clamp(4.0, 24.0);
                    offset.y = px((f32::from(offset.y) + step).clamp(-max_y, 0.0));
                    st.base_handle.set_offset(offset);
                } else if local_y > vh - edge_zone {
                    let step = ((local_y - (vh - edge_zone)) * 0.6).clamp(4.0, 24.0);
                    offset.y = px((f32::from(offset.y) - step).clamp(-max_y, 0.0));
                    st.base_handle.set_offset(offset);
                }
            }
            (bounds, (-f32::from(offset.y)).max(0.0))
        };

        let vw = f32::from(bounds.size.width);
        let vh = f32::from(bounds.size.height);
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let local_x = (f32::from(ev.position.x) - f32::from(bounds.origin.x)).clamp(0.0, vw);
        let local_y = (f32::from(ev.position.y) - f32::from(bounds.origin.y)).clamp(0.0, vh);
        let cur = (local_x, local_y + scroll_y);

        let (rect, active, base_selection, additive) = {
            let Some(m) = &mut self.marquee else {
                return;
            };
            m.current_content = cur;
            let dx = cur.0 - m.anchor_content.0;
            let dy = cur.1 - m.anchor_content.1;
            if !m.active && (dx * dx + dy * dy).sqrt() >= 4.0 {
                m.active = true;
            }
            (
                (m.anchor_content.0, m.anchor_content.1, cur.0, cur.1),
                m.active,
                m.base_selection.clone(),
                m.additive,
            )
        };

        if active {
            let cols = self.grid_columns();
            let row_h = self.grid_zoom().row_h;
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let hits = compute_marquee_hits(
                rect,
                tab.view_mode,
                tab.model.visible_indices.len(),
                vw,
                cols,
                row_h,
            );
            let mut selected = if additive {
                base_selection
            } else {
                HashSet::new()
            };
            let primary = hits.last().copied();
            for idx in hits {
                selected.insert(idx);
            }
            let primary = primary.or_else(|| selected.iter().copied().next());
            tab.model.set_selection(selected, primary);
            cx.notify();
        }
    }

    /// Displays a transient floating pill toast that auto-dismisses after `duration`.
    pub fn show_toast(
        &mut self,
        message: impl Into<String>,
        is_error: bool,
        undo_trash_paths: Option<Vec<String>>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let id = self.toast_gen;
        self.toast = Some(ToastState {
            id,
            message: message.into(),
            is_error,
            undo_trash_paths,
        });
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |view, cx| {
                if view.toast.as_ref().is_some_and(|t| t.id == id) {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast.take().is_some() {
            cx.notify();
        }
    }

    /// Restores the most recently trashed items referenced by the active Undo toast.
    pub fn undo_last_trash(&mut self, cx: &mut Context<Self>) {
        let Some(orig_paths) = self.toast.take().and_then(|t| t.undo_trash_paths) else {
            cx.notify();
            return;
        };
        if orig_paths.is_empty() {
            cx.notify();
            return;
        }
        let Ok(trash_uri) = ScribaUri::parse("trash:///") else {
            cx.notify();
            return;
        };
        let vfs = self.services.vfs.clone();
        let interop = self.services.interop.clone();
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let rx = vfs.read_dir(&trash_uri);
            let mut entries = Vec::new();
            while let Ok(Ok(batch)) = rx.recv().await {
                entries.extend(batch);
            }
            let mut to_restore = Vec::new();
            for orig in &orig_paths {
                let best = entries
                    .iter()
                    .filter(|e| e.trash_orig_path.as_deref() == Some(orig.as_str()))
                    .max_by_key(|e| e.trash_deleted_at);
                if let Some(entry) = best {
                    to_restore.push(entry.uri.clone());
                }
            }
            if to_restore.is_empty() {
                let _ = this.update(cx, |view, cx| {
                    view.show_toast(
                        "Could not find trashed item to restore",
                        true,
                        None,
                        Duration::from_secs(4),
                        cx,
                    );
                });
                return;
            }
            let count = to_restore.len();
            let res = interop.restore_trashed(&to_restore).await;
            let _ = this.update(cx, |view, cx| {
                let active = view.active_pane;
                match res {
                    Ok(()) => {
                        view.refresh_pane(active, cx);
                        if view.split_enabled {
                            view.refresh_pane(active.other(), cx);
                        }
                        let msg = if count == 1 {
                            "Restored 1 item from trash".to_string()
                        } else {
                            format!("Restored {count} items from trash")
                        };
                        view.show_toast(msg, false, None, Duration::from_millis(2500), cx);
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Restore failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(5),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    /// Completes an active rubber-band drag selection and refreshes the preview pane.
    pub fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        if self.marquee.take().is_some() {
            self.refresh_preview(cx);
            cx.notify();
        }
    }

    /// Refreshes the Git repository snapshot for the active pane asynchronously.
    pub fn refresh_git_state(&mut self, cx: &mut Context<Self>) {
        self.git_gen = self.git_gen.wrapping_add(1);
        let gen_id = self.git_gen;
        let uri = self.active_pane_state().tab().uri.clone();
        let Some(local_dir) = uri.to_local_path() else {
            self.git_snapshot = None;
            self.git_panel.editing_commit = false;
            self.git_panel.branch_picker_open = false;
            self.git_panel.branch_query.clear();
            self.git_panel.branch_selected = 0;
            self.git_panel.diff_loading = false;
            self.git_panel.history_loading = false;
            self.git_panel.branches_loading = false;
            self.git_panel.diff_gen = self.git_panel.diff_gen.wrapping_add(1);
            self.git_panel.history_gen = self.git_panel.history_gen.wrapping_add(1);
            self.git_panel.branches_gen = self.git_panel.branches_gen.wrapping_add(1);
            return;
        };
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let snap = git.inspect_dir(&local_dir).await;
            let _ = this.update(cx, |view, cx| {
                if view.git_gen != gen_id {
                    return;
                }
                let changed_root = view
                    .git_snapshot
                    .as_ref()
                    .map(|s| &s.repo_root)
                    != snap.as_ref().map(|s| &s.repo_root);
                view.git_snapshot = snap;
                if changed_root {
                    view.git_panel.history.clear();
                    view.git_panel.history_loading = false;
                    view.git_panel.history_gen = view.git_panel.history_gen.wrapping_add(1);
                    view.git_panel.branches.clear();
                    view.git_panel.branches_loading = false;
                    view.git_panel.branches_gen = view.git_panel.branches_gen.wrapping_add(1);
                    view.git_panel.editing_commit = false;
                    view.git_panel.branch_picker_open = false;
                    view.git_panel.branch_query.clear();
                    view.git_panel.branch_selected = 0;
                    view.git_panel.selected_change = None;
                    view.git_panel.selected_commit = None;
                    view.git_panel.diff = None;
                    view.git_panel.diff_loading = false;
                    view.git_panel.diff_gen = view.git_panel.diff_gen.wrapping_add(1);
                }
                if view.git_snapshot.is_some()
                    && view.git_panel_visible
                    && view.git_panel.active_tab == GitPanelTab::History
                    && changed_root
                {
                    view.git_load_history(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_load_history(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        self.git_panel.history_gen = self.git_panel.history_gen.wrapping_add(1);
        let gen_id = self.git_panel.history_gen;
        self.git_panel.history_loading = true;
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.history(&root, 200).await;
            let _ = this.update(cx, |view, cx| {
                if view.git_panel.history_gen != gen_id
                    || !view
                        .git_snapshot
                        .as_ref()
                        .is_some_and(|s| s.repo_root == root)
                {
                    return;
                }
                view.git_panel.history_loading = false;
                match res {
                    Ok(commits) => view.git_panel.history = commits,
                    Err(err) => {
                        view.show_toast(
                            format!("Git log failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_load_working_diff(
        &mut self,
        rel_path: String,
        staged: bool,
        untracked: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        self.git_panel.diff_gen = self.git_panel.diff_gen.wrapping_add(1);
        let gen_id = self.git_panel.diff_gen;
        self.git_panel.selected_change = Some((rel_path.clone(), staged));
        self.git_panel.selected_commit = None;
        self.git_panel.diff_loading = true;
        self.git_panel.diff = None;
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.working_diff(&root, &rel_path, staged, untracked).await;
            let _ = this.update(cx, |view, cx| {
                if view.git_panel.diff_gen != gen_id
                    || !view
                        .git_snapshot
                        .as_ref()
                        .is_some_and(|s| s.repo_root == root)
                {
                    return;
                }
                view.git_panel.diff_loading = false;
                match res {
                    Ok(diff) => view.git_panel.diff = Some(diff),
                    Err(err) => {
                        view.show_toast(
                            format!("Diff failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_load_commit_diff(&mut self, sha: String, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        self.git_panel.diff_gen = self.git_panel.diff_gen.wrapping_add(1);
        let gen_id = self.git_panel.diff_gen;
        self.git_panel.selected_commit = Some(sha.clone());
        self.git_panel.selected_change = None;
        self.git_panel.diff_loading = true;
        self.git_panel.diff = None;
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.commit_diff(&root, &sha).await;
            let _ = this.update(cx, |view, cx| {
                if view.git_panel.diff_gen != gen_id
                    || !view
                        .git_snapshot
                        .as_ref()
                        .is_some_and(|s| s.repo_root == root)
                {
                    return;
                }
                view.git_panel.diff_loading = false;
                match res {
                    Ok(diff) => view.git_panel.diff = Some(diff),
                    Err(err) => {
                        view.show_toast(
                            format!("Commit diff failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_stage(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        let git = self.services.git.clone();
        let cleared_rel = rel_path.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.stage(&root, &[rel_path]).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.show_toast(format!("Stage failed: {err}"), true, None, Duration::from_secs(4), cx);
                } else {
                    if view
                        .git_panel
                        .selected_change
                        .as_ref()
                        .is_some_and(|(p, staged)| !*staged && p == &cleared_rel)
                    {
                        view.git_panel.selected_change = None;
                        view.git_panel.diff = None;
                        view.git_panel.diff_loading = false;
                        view.git_panel.diff_gen = view.git_panel.diff_gen.wrapping_add(1);
                    }
                    view.refresh_git_state(cx);
                }
            });
        })
        .detach();
    }

    pub fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.stage_all(&root).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.show_toast(format!("Stage all failed: {err}"), true, None, Duration::from_secs(4), cx);
                } else {
                    view.git_panel.selected_change = None;
                    view.git_panel.diff = None;
                    view.git_panel.diff_loading = false;
                    view.git_panel.diff_gen = view.git_panel.diff_gen.wrapping_add(1);
                    view.refresh_git_state(cx);
                }
            });
        })
        .detach();
    }

    pub fn git_unstage(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        let git = self.services.git.clone();
        let cleared_rel = rel_path.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.unstage(&root, &[rel_path]).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.show_toast(format!("Unstage failed: {err}"), true, None, Duration::from_secs(4), cx);
                } else {
                    if view
                        .git_panel
                        .selected_change
                        .as_ref()
                        .is_some_and(|(p, staged)| *staged && p == &cleared_rel)
                    {
                        view.git_panel.selected_change = None;
                        view.git_panel.diff = None;
                        view.git_panel.diff_loading = false;
                        view.git_panel.diff_gen = view.git_panel.diff_gen.wrapping_add(1);
                    }
                    view.refresh_git_state(cx);
                }
            });
        })
        .detach();
    }

    pub fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.unstage_all(&root).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.show_toast(format!("Unstage all failed: {err}"), true, None, Duration::from_secs(4), cx);
                } else {
                    view.git_panel.selected_change = None;
                    view.git_panel.diff = None;
                    view.git_panel.diff_loading = false;
                    view.git_panel.diff_gen = view.git_panel.diff_gen.wrapping_add(1);
                    view.refresh_git_state(cx);
                }
            });
        })
        .detach();
    }

    pub fn git_commit(&mut self, cx: &mut Context<Self>) {
        let Some((root, staged_count)) = self
            .git_snapshot
            .as_ref()
            .map(|s| (s.repo_root.clone(), s.staged_count()))
        else {
            return;
        };
        let msg = self.git_panel.commit_message.trim().to_string();
        if msg.is_empty() || self.git_panel.busy_action.is_some() {
            return;
        }
        if staged_count == 0 {
            self.show_toast(
                "Stage changes before committing",
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        self.git_panel.busy_action = Some("commit");
        self.git_panel.editing_commit = false;
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.commit(&root, &msg).await;
            let _ = this.update(cx, |view, cx| {
                view.git_panel.busy_action = None;
                match res {
                    Ok(_) => {
                        view.git_panel.commit_message.clear();
                        view.git_panel.diff = None;
                        view.git_panel.selected_change = None;
                        view.refresh_git_state(cx);
                        view.git_load_history(cx);
                        view.show_toast("Committed changes", false, None, Duration::from_secs(3), cx);
                    }
                    Err(err) => {
                        view.show_toast(format!("Commit failed: {err}"), true, None, Duration::from_secs(5), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_pull(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        self.git_panel.busy_action = Some("pull");
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.pull(&root).await;
            let _ = this.update(cx, |view, cx| {
                view.git_panel.busy_action = None;
                match res {
                    Ok(summary) => {
                        let active = view.active_pane;
                        view.refresh_pane(active, cx);
                        view.git_load_history(cx);
                        view.show_toast(summary, false, None, Duration::from_secs(3), cx);
                    }
                    Err(err) => {
                        view.show_toast(format!("Pull failed: {err}"), true, None, Duration::from_secs(5), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_push(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        self.git_panel.busy_action = Some("push");
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.push(&root).await;
            let _ = this.update(cx, |view, cx| {
                view.git_panel.busy_action = None;
                match res {
                    Ok(summary) => {
                        view.refresh_git_state(cx);
                        view.show_toast(summary, false, None, Duration::from_secs(3), cx);
                    }
                    Err(err) => {
                        view.show_toast(format!("Push failed: {err}"), true, None, Duration::from_secs(5), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_git_branch_picker(&mut self, cx: &mut Context<Self>) {
        self.git_panel.branch_picker_open = !self.git_panel.branch_picker_open;
        let git_panel_active = self.git_panel_visible && self.git_snapshot.is_some();
        if git_panel_active && self.git_panel.branch_picker_open {
            self.git_panel.branch_query.clear();
            self.git_panel.branch_selected = 0;
            self.git_panel.editing_commit = false;
            self.input_mode = InputMode::None;
            self.git_load_branches(cx);
        } else {
            self.git_panel.branch_query.clear();
            self.git_panel.branch_selected = 0;
        }
        cx.notify();
    }

    pub fn git_load_branches(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        self.git_panel.branches_gen = self.git_panel.branches_gen.wrapping_add(1);
        let gen_id = self.git_panel.branches_gen;
        self.git_panel.branches_loading = true;
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.list_branches(&root).await;
            let _ = this.update(cx, |view, cx| {
                if view.git_panel.branches_gen != gen_id
                    || !view
                        .git_snapshot
                        .as_ref()
                        .is_some_and(|s| s.repo_root == root)
                {
                    return;
                }
                view.git_panel.branches_loading = false;
                match res {
                    Ok(branches) => {
                        view.git_panel.branches = branches;
                        view.git_panel.branch_selected = 0;
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Failed to list branches: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_checkout_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        self.git_panel.branch_picker_open = false;
        self.git_panel.branch_query.clear();
        self.git_panel.busy_action = Some("checkout");
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.checkout_branch(&root, &branch).await;
            let _ = this.update(cx, |view, cx| {
                view.git_panel.busy_action = None;
                match res {
                    Ok(switched) => {
                        view.git_panel.diff = None;
                        view.git_panel.selected_change = None;
                        view.git_panel.selected_commit = None;
                        view.git_panel.branches.clear();
                        let active = view.active_pane;
                        view.refresh_pane(active, cx);
                        view.refresh_git_state(cx);
                        view.git_load_history(cx);
                        view.show_toast(
                            format!("Switched to branch \"{switched}\""),
                            false,
                            None,
                            Duration::from_secs(3),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Checkout failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(5),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(root) = self.git_snapshot.as_ref().map(|s| s.repo_root.clone()) else {
            return;
        };
        if self.git_panel.busy_action.is_some() {
            return;
        }
        self.git_panel.branch_picker_open = false;
        self.git_panel.branch_query.clear();
        self.git_panel.busy_action = Some("create_branch");
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = git.create_branch(&root, &name).await;
            let _ = this.update(cx, |view, cx| {
                view.git_panel.busy_action = None;
                match res {
                    Ok(created) => {
                        view.git_panel.diff = None;
                        view.git_panel.selected_change = None;
                        view.git_panel.selected_commit = None;
                        view.git_panel.branches.clear();
                        let active = view.active_pane;
                        view.refresh_pane(active, cx);
                        view.refresh_git_state(cx);
                        view.git_load_history(cx);
                        view.show_toast(
                            format!("Created branch \"{created}\""),
                            false,
                            None,
                            Duration::from_secs(3),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Create branch failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(5),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn git_confirm_branch_query(&mut self, cx: &mut Context<Self>) {
        let items = crate::views::git_panel::branch_picker_items(
            &self.git_panel.branches,
            &self.git_panel.branch_query,
        );
        let Some(selected) = items
            .get(self.git_panel.branch_selected.min(items.len().saturating_sub(1)))
            .cloned()
        else {
            self.git_panel.branch_picker_open = false;
            self.git_panel.branch_query.clear();
            self.git_panel.branch_selected = 0;
            cx.notify();
            return;
        };
        match selected {
            crate::views::git_panel::BranchPickerItem::Branch(name) => {
                if self
                    .git_snapshot
                    .as_ref()
                    .is_some_and(|s| s.branch == name)
                {
                    self.git_panel.branch_picker_open = false;
                    self.git_panel.branch_query.clear();
                    self.git_panel.branch_selected = 0;
                    cx.notify();
                } else {
                    self.git_checkout_branch(name, cx);
                }
            }
            crate::views::git_panel::BranchPickerItem::Create(name) => {
                self.git_create_branch(name, cx);
            }
        }
    }

    pub fn open_github(&mut self, cx: &mut Context<Self>) {
        if let Ok(uri) = ScribaUri::parse("github:///") {
            let pane = self.active_pane;
            self.navigate_pane(pane, uri, true, cx);
        }
        if !self.github_status.is_signed_in() {
            self.open_github_login_modal(cx);
        }
    }

    pub fn open_github_login_modal(&mut self, cx: &mut Context<Self>) {
        self.dismiss_transient_inputs();
        self.github_login_modal = Some(GitHubLoginModalState {
            token_buf: String::new(),
            loading: false,
            error: None,
        });
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let avail = gh.has_gh_cli_session().await;
            let _ = this.update(cx, |view, cx| {
                view.github_gh_available = avail;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn github_sign_in_gh_cli(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.github_login_modal {
            m.loading = true;
            m.error = None;
        }
        cx.notify();
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gh.sign_in_with_gh_cli().await;
            let _ = this.update(cx, |view, cx| {
                view.finish_github_sign_in(res, cx);
            });
        })
        .detach();
    }

    pub fn github_sign_in_token(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self
            .github_login_modal
            .as_ref()
            .map(|m| m.token_buf.trim().to_string())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        if let Some(m) = &mut self.github_login_modal {
            m.loading = true;
            m.error = None;
        }
        cx.notify();
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gh.sign_in_with_token(&token).await;
            let _ = this.update(cx, |view, cx| {
                view.finish_github_sign_in(res, cx);
            });
        })
        .detach();
    }

    pub fn refresh_github_avatar(&mut self, cx: &mut Context<Self>) {
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let path = gh.fetch_avatar().await;
            let _ = this.update(cx, |view, cx| {
                if view.github_avatar_path != path {
                    view.github_avatar_path = path;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_github_sign_in(
        &mut self,
        res: Result<CloudAccountStatus, scriba_core::VfsError>,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(status) => {
                let name = status.username().unwrap_or("GitHub").to_string();
                self.github_status = status;
                self.github_login_modal = None;
                self.refresh_github_avatar(cx);
                self.show_toast(
                    format!("Signed in to GitHub as @{name}"),
                    false,
                    None,
                    Duration::from_secs(3),
                    cx,
                );
                if let Ok(uri) = ScribaUri::parse("github:///") {
                    let pane = self.active_pane;
                    self.navigate_pane(pane, uri, true, cx);
                }
            }
            Err(err) => {
                if let Some(m) = &mut self.github_login_modal {
                    m.loading = false;
                    m.error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    pub fn github_sign_out(&mut self, cx: &mut Context<Self>) {
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = gh.sign_out().await;
            let _ = this.update(cx, |view, cx| {
                view.github_status = CloudAccountStatus::SignedOut;
                view.github_active_repo = None;
                view.github_avatar_path = None;
                view.github_account_menu_open = false;
                view.show_toast("Signed out of GitHub", false, None, Duration::from_secs(3), cx);
                let pane = view.active_pane;
                if view.pane_state(pane).tab().uri.scheme() == "github" {
                    view.refresh_pane(pane, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn default_clone_destination(&self, repo_name: &str) -> String {
        if self.split_enabled {
            let other = self.active_pane.other();
            if let Some(dir) = self.pane_state(other).tab().uri.to_local_path()
                && dir.is_dir()
            {
                return dir.join(repo_name).to_string_lossy().into_owned();
            }
        }
        if let Some(home) = self.user_dirs.home.to_local_path() {
            let prog = home.join("Programare");
            if prog.is_dir() {
                return prog.join(repo_name).to_string_lossy().into_owned();
            }
            return home.join(repo_name).to_string_lossy().into_owned();
        }
        format!("/tmp/{repo_name}")
    }

    fn make_clone_modal_state(
        &self,
        meta: &GitHubRepoSummary,
        subpath: Option<String>,
    ) -> GitHubCloneModalState {
        let scope = if subpath.is_some() {
            CloneScope::Partial
        } else {
            CloneScope::Full
        };
        let base_dest = self.default_clone_destination(&meta.name);
        let dest_buf = if let Some(ref sub) = subpath
            && std::path::Path::new(&base_dest).exists()
        {
            let tail = sub.rsplit('/').next().unwrap_or(sub);
            self.default_clone_destination(&format!("{}-{tail}", meta.name))
        } else {
            base_dest
        };
        GitHubCloneModalState {
            repo_full_name: meta.full_name.clone(),
            clone_url: meta.clone_url.clone(),
            dest_buf,
            subpath,
            scope,
            cloning: false,
            error: None,
        }
    }

    pub fn open_github_clone_modal(&mut self, cx: &mut Context<Self>) {
        let uri = self.active_pane_state().tab().uri.clone();
        let subpath = self.services.github.repo_subpath(&uri);
        if let Some(meta) = self.github_active_repo.clone() {
            self.github_clone_modal = Some(self.make_clone_modal_state(&meta, subpath));
            cx.notify();
            return;
        }
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(meta) = gh.repo_summary(&uri).await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.github_active_repo = Some(meta.clone());
                view.github_clone_modal = Some(view.make_clone_modal_state(&meta, subpath));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_github_clone_selected(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.active_pane_state().tab().model.selected_entry().cloned() else {
            return;
        };
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(meta) = gh.repo_summary(&entry.uri).await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.github_clone_modal = Some(view.make_clone_modal_state(&meta, None));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submit_github_clone(&mut self, cx: &mut Context<Self>) {
        let (url, dest_str, full_name, partial_subpath) = match &self.github_clone_modal {
            Some(m) if !m.cloning => {
                let partial = if m.scope == CloneScope::Partial {
                    m.subpath.clone()
                } else {
                    None
                };
                (
                    m.clone_url.clone(),
                    m.dest_buf.trim().to_string(),
                    m.repo_full_name.clone(),
                    partial,
                )
            }
            _ => return,
        };
        if dest_str.is_empty() {
            return;
        }
        let dest_path = PathBuf::from(&dest_str);
        if dest_path.exists() {
            if let Some(m) = &mut self.github_clone_modal {
                m.error = Some("Destination already exists".into());
            }
            cx.notify();
            return;
        }
        if let Some(m) = &mut self.github_clone_modal {
            m.cloning = true;
            m.error = None;
        }
        cx.notify();
        let git = self.services.git.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = match partial_subpath.as_deref() {
                Some(sub) => git.clone_repo_partial(&url, &dest_path, sub).await,
                None => git.clone_repo(&url, &dest_path).await,
            };
            let _ = this.update(cx, |view, cx| match res {
                Ok(cloned) => {
                    view.github_clone_modal = None;
                    let pane = view.active_pane;
                    let (target_dir, toast_msg) = match partial_subpath.as_deref() {
                        Some(sub) => {
                            let sub_dir = cloned.join(sub);
                            let dest = if sub_dir.is_dir() { sub_dir } else { cloned };
                            (dest, format!("Partially cloned {full_name}/{sub}"))
                        }
                        None => (cloned, format!("Cloned {full_name}")),
                    };
                    let uri = ScribaUri::from_local_path(&target_dir);
                    view.navigate_pane(pane, uri, true, cx);
                    view.show_toast(toast_msg, false, None, Duration::from_secs(3), cx);
                }
                Err(err) => {
                    if let Some(m) = &mut view.github_clone_modal {
                        m.cloning = false;
                        m.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- Google Drive integration ----

    pub fn open_gdrive(&mut self, cx: &mut Context<Self>) {
        if let Ok(uri) = ScribaUri::parse("gdrive://my-drive") {
            let pane = self.active_pane;
            self.navigate_pane(pane, uri, true, cx);
        }
    }

    pub fn open_gdrive_login_modal(&mut self, cx: &mut Context<Self>) {
        let (client_id_buf, client_secret_buf) = self.services.gdrive.saved_client_credentials();
        self.gdrive_login_modal = Some(GDriveLoginModalState {
            client_id_buf,
            client_secret_buf,
            token_buf: String::new(),
            active_field: GDriveLoginField::ClientId,
            waiting_browser: false,
            loading: false,
            error: None,
        });
        cx.notify();
    }

    pub fn close_gdrive_login_modal(&mut self, cx: &mut Context<Self>) {
        if self
            .gdrive_login_modal
            .as_ref()
            .is_some_and(|m| m.waiting_browser)
        {
            self.services.gdrive.cancel_oauth_sign_in();
        }
        self.gdrive_login_modal = None;
        cx.notify();
    }

    pub fn refresh_gdrive_quota(&mut self, cx: &mut Context<Self>) {
        if !self.gdrive_status.is_signed_in() {
            return;
        }
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let quota = gd.storage_quota().await;
            let _ = this.update(cx, |view, cx| {
                view.gdrive_quota = quota;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn gdrive_sign_in_goa(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.gdrive_login_modal {
            m.loading = true;
            m.error = None;
        }
        cx.notify();
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gd.sign_in_with_goa().await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(status) => {
                    let msg = format!(
                        "Signed in to Google Drive as {}",
                        status.username().unwrap_or("account")
                    );
                    view.gdrive_status = status;
                    view.gdrive_login_modal = None;
                    view.refresh_gdrive_quota(cx);
                    view.show_toast(msg, false, None, Duration::from_secs(3), cx);
                    let pane = view.active_pane;
                    if view.pane_state(pane).tab().uri.scheme() == "gdrive" {
                        view.refresh_pane(pane, cx);
                    } else {
                        view.open_gdrive(cx);
                    }
                }
                Err(err) => {
                    if let Some(m) = &mut view.gdrive_login_modal {
                        m.loading = false;
                        m.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn gdrive_sign_in_oauth(&mut self, cx: &mut Context<Self>) {
        let (client_id, client_secret) = match &self.gdrive_login_modal {
            Some(m) if !m.loading && !m.waiting_browser => (
                m.client_id_buf.trim().to_string(),
                m.client_secret_buf.trim().to_string(),
            ),
            _ => return,
        };
        if client_id.is_empty() {
            return;
        }
        if let Some(m) = &mut self.gdrive_login_modal {
            m.waiting_browser = true;
            m.error = None;
        }
        cx.notify();
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gd.start_oauth_pkce_sign_in(&client_id, &client_secret).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(status) => {
                    let msg = format!(
                        "Signed in to Google Drive as {}",
                        status.username().unwrap_or("account")
                    );
                    view.gdrive_status = status;
                    view.gdrive_login_modal = None;
                    view.refresh_gdrive_quota(cx);
                    view.show_toast(msg, false, None, Duration::from_secs(3), cx);
                    let pane = view.active_pane;
                    if view.pane_state(pane).tab().uri.scheme() == "gdrive" {
                        view.refresh_pane(pane, cx);
                    } else {
                        view.open_gdrive(cx);
                    }
                }
                Err(err) => {
                    if let Some(m) = &mut view.gdrive_login_modal {
                        m.waiting_browser = false;
                        m.loading = false;
                        m.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn gdrive_sign_in_token(&mut self, cx: &mut Context<Self>) {
        let token = match &self.gdrive_login_modal {
            Some(m) if !m.loading && !m.waiting_browser => m.token_buf.trim().to_string(),
            _ => return,
        };
        if token.is_empty() {
            return;
        }
        if let Some(m) = &mut self.gdrive_login_modal {
            m.loading = true;
            m.error = None;
        }
        cx.notify();
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gd.sign_in_with_access_token(&token).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(status) => {
                    let msg = format!(
                        "Signed in to Google Drive as {}",
                        status.username().unwrap_or("account")
                    );
                    view.gdrive_status = status;
                    view.gdrive_login_modal = None;
                    view.refresh_gdrive_quota(cx);
                    view.show_toast(msg, false, None, Duration::from_secs(3), cx);
                    let pane = view.active_pane;
                    if view.pane_state(pane).tab().uri.scheme() == "gdrive" {
                        view.refresh_pane(pane, cx);
                    } else {
                        view.open_gdrive(cx);
                    }
                }
                Err(err) => {
                    if let Some(m) = &mut view.gdrive_login_modal {
                        m.loading = false;
                        m.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn gdrive_sign_out(&mut self, cx: &mut Context<Self>) {
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = gd.sign_out().await;
            let _ = this.update(cx, |view, cx| {
                view.gdrive_status = CloudAccountStatus::SignedOut;
                view.gdrive_quota = None;
                view.show_toast("Signed out of Google Drive", false, None, Duration::from_secs(3), cx);
                let pane = view.active_pane;
                if view.pane_state(pane).tab().uri.scheme() == "gdrive" {
                    view.refresh_pane(pane, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_gdrive_in_browser(&mut self, cx: &mut Context<Self>) {
        let uri = self.active_pane_state().tab().uri.clone();
        let url = self.services.gdrive.web_url(&uri);
        self.open_url_external(&url, cx);
    }

    pub fn upload_local_paths_to_gdrive(
        &mut self,
        pane_id: PaneId,
        sources: Vec<PathBuf>,
        dest_uri: ScribaUri,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            return;
        }
        let count = sources.len();
        self.show_toast(
            format!("Uploading {count} item(s) to Google Drive…"),
            false,
            None,
            Duration::from_secs(4),
            cx,
        );
        let gd = self.services.gdrive.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = gd.upload_local_paths(&sources, &dest_uri).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(n) => {
                    view.show_toast(
                        format!("Uploaded {n} file(s) to Google Drive"),
                        false,
                        None,
                        Duration::from_secs(3),
                        cx,
                    );
                    if view.pane_state(pane_id).tab().uri == dest_uri {
                        view.refresh_pane(pane_id, cx);
                    }
                    view.refresh_gdrive_quota(cx);
                }
                Err(err) => {
                    view.show_toast(
                        format!("Upload failed: {err}"),
                        true,
                        None,
                        Duration::from_secs(5),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn open_github_in_browser(&mut self, cx: &mut Context<Self>) {
        let uri = self.active_pane_state().tab().uri.clone();
        let url = self.services.github.web_url(&uri);
        self.open_url_external(&url, cx);
    }

    pub fn open_url_external(&mut self, url: &str, cx: &mut Context<Self>) {
        let Ok(uri) = ScribaUri::parse(url) else {
            return;
        };
        let interop = self.services.interop.clone();
        cx.spawn(async move |_this: WeakEntity<Self>, _cx: &mut AsyncApp| {
            let _ = interop.open_default(&[uri], None).await;
        })
        .detach();
        cx.notify();
    }

    pub fn refresh_github_repo_meta(&mut self, cx: &mut Context<Self>) {
        self.github_repo_gen = self.github_repo_gen.wrapping_add(1);
        let gen_id = self.github_repo_gen;
        let uri = self.active_pane_state().tab().uri.clone();
        if uri.scheme() != "github" {
            self.github_active_repo = None;
            return;
        }
        let gh = self.services.github.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let meta = gh.repo_summary(&uri).await;
            let _ = this.update(cx, |view, cx| {
                if view.github_repo_gen != gen_id {
                    return;
                }
                view.github_active_repo = meta;
                cx.notify();
            });
        })
        .detach();
    }

    /// Navigates a pane's active tab to `uri`, streaming batches off the main thread.
    pub fn navigate_pane(
        &mut self,
        pane_id: PaneId,
        uri: ScribaUri,
        push_history: bool,
        cx: &mut Context<Self>,
    ) {
        let dir_changed = self.pane_state(pane_id).tab().uri != uri;
        self.marquee = None;
        if push_history || dir_changed {
            self.dismiss_transient_inputs();
            self.input_mode = InputMode::None;
        }
        self.thumbnail_epoch = next_thumbnail_epoch();
        if dir_changed {
            self.thumbnail_missing.clear();
        }
        let (prev_selected, prev_selected_uris) = {
            let pane = self.pane_state(pane_id);
            let tab = pane.tab();
            if !dir_changed {
                if let Some(pending) = pane.pending_highlight_uri.clone() {
                    (Some(pending), Vec::new())
                } else {
                    (tab.model.selected_uri(), tab.model.selected_uris())
                }
            } else {
                (None, Vec::new())
            }
        };

        let load_gen = {
            let pane = self.pane_state_mut(pane_id);
            let next_gen = pane.next_load_gen();
            if dir_changed {
                pane.pending_highlight_uri = None;
                pane.next_search_gen();
                pane.search_task = None;
            }
            let tab = pane.tab_mut();
            if dir_changed {
                if push_history {
                    let prev = std::mem::replace(&mut tab.uri, uri.clone());
                    tab.back_stack.push(prev);
                    tab.forward_stack.clear();
                } else {
                    tab.uri = uri.clone();
                }
                tab.model.filter.query.clear();
                tab.model.clear_search_results();
                tab.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
            } else {
                tab.uri = uri.clone();
            }
            tab.model.clear_selection();
            tab.model.entries = Arc::new(Vec::new());
            tab.model.visible_indices.clear();
            tab.model.loading = true;
            tab.model.error = None;
            next_gen
        };

        self.status_message = None;
        let rx = self.services.vfs.read_dir(&uri);
        let load_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut accum = Vec::new();
            while let Ok(batch_res) = rx.recv().await {
                match batch_res {
                    Ok(batch) => {
                        accum.extend(batch);
                        let snapshot = Arc::new(accum.clone());
                        let ok = this.update(cx, |view, cx| {
                            let pane = view.pane_state_mut(pane_id);
                            if pane.load_gen != load_gen {
                                return;
                            }
                            pane.tab_mut().model.entries = snapshot;
                            view.schedule_sort_preserving(
                                pane_id,
                                prev_selected_uris.clone(),
                                prev_selected.clone(),
                                cx,
                            );
                            cx.notify();
                        });
                        if ok.is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        let _ = this.update(cx, |view, cx| {
                            let pane = view.pane_state_mut(pane_id);
                            if pane.load_gen != load_gen {
                                return;
                            }
                            pane.tab_mut().model.loading = false;
                            pane.tab_mut().graph.loading = false;
                            pane.tab_mut().model.error = Some(err.to_string());
                            cx.notify();
                        });
                        return;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                let is_graph = {
                    let pane = view.pane_state_mut(pane_id);
                    if pane.load_gen != load_gen {
                        return;
                    }
                    pane.tab_mut().model.loading = false;
                    pane.tab().view_mode == ViewMode::Graph
                };
                view.schedule_sort_preserving(
                    pane_id,
                    prev_selected_uris.clone(),
                    prev_selected.clone(),
                    cx,
                );
                if is_graph {
                    view.refresh_graph_for_pane(pane_id, cx);
                }
                cx.notify();
            });
        });

        let vfs = self.services.vfs.clone();
        let watch_uri = uri.clone();
        let watch_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(watch_rx) = vfs.watch(&watch_uri).await else {
                return;
            };
            while let Ok(_event) = watch_rx.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let ok = this.update(cx, |view, cx| {
                    let pane = view.pane_state(pane_id);
                    if pane.load_gen == load_gen && pane.tab().uri == watch_uri {
                        view.navigate_pane(pane_id, watch_uri.clone(), false, cx);
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        let pane = self.pane_state_mut(pane_id);
        pane.load_task = Some(load_task);
        pane.watch_task = Some(watch_task);
        if pane_id == self.active_pane {
            if dir_changed {
                self.refresh_preview(cx);
            }
            self.refresh_git_state(cx);
            self.refresh_github_repo_meta(cx);
        }
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.refresh_graph_for_pane(pane_id, cx);
        }
        cx.notify();
    }

    /// Cancels any active recursive subfolder search on `pane_id`.
    pub fn stop_recursive_search(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let pane = self.pane_state_mut(pane_id);
        pane.next_search_gen();
        pane.search_task = None;
        pane.tab_mut().model.searching = false;
        cx.notify();
    }

    /// Updates the live search query: filters the current folder immediately (0ms),
    /// then streams recursive subfolder matches asynchronously on local mounts.
    pub fn update_filter_query(
        &mut self,
        pane_id: PaneId,
        query: String,
        cx: &mut Context<Self>,
    ) {
        let (root_uri, show_hidden, is_empty) = {
            let pane = self.pane_state_mut(pane_id);
            pane.next_search_gen();
            pane.search_task = None;
            let tab = pane.tab_mut();
            tab.model.filter.query = query.clone();
            tab.model.clear_search_results();
            (
                tab.uri.clone(),
                tab.model.filter.show_hidden,
                query.trim().is_empty(),
            )
        };

        self.schedule_sort_inner(pane_id, Vec::new(), None, true, cx);

        if is_empty || !root_uri.is_local_file() {
            cx.notify();
            return;
        }

        let search_gen = {
            let pane = self.pane_state_mut(pane_id);
            pane.tab_mut().model.searching = true;
            pane.next_search_gen()
        };
        cx.notify();

        let vfs = self.services.vfs.clone();
        let search_uri = root_uri.clone();
        let search_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(90))
                .await;

            let still_active = this
                .update(cx, |view, _cx| {
                    let pane = view.pane_state(pane_id);
                    pane.search_gen == search_gen && pane.tab().uri == search_uri
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }

            let rx = vfs.search_recursive(&search_uri, &query, show_hidden);
            let mut accum = Vec::new();
            while let Ok(batch_res) = rx.recv().await {
                if let Ok(batch) = batch_res {
                    accum.extend(batch);
                    let snapshot = Arc::new(accum.clone());
                    let ok = this.update(cx, |view, cx| {
                        let pane = view.pane_state_mut(pane_id);
                        if pane.search_gen != search_gen || pane.tab().uri != search_uri {
                            return;
                        }
                        let keep = pane.tab().model.selected_uri();
                        pane.tab_mut().model.search_entries = snapshot;
                        view.schedule_sort_inner(pane_id, Vec::new(), keep, false, cx);
                        cx.notify();
                    });
                    if ok.is_err() {
                        return;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                let pane = view.pane_state_mut(pane_id);
                if pane.search_gen == search_gen && pane.tab().uri == search_uri {
                    pane.tab_mut().model.searching = false;
                    cx.notify();
                }
            });
        });

        self.pane_state_mut(pane_id).search_task = Some(search_task);
    }

    /// Recomputes `visible_indices` on GPUI's `BackgroundExecutor`.
    pub fn schedule_sort(
        &mut self,
        pane_id: PaneId,
        preserve_uri: Option<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        self.schedule_sort_inner(pane_id, Vec::new(), preserve_uri, true, cx);
    }

    fn schedule_sort_preserving(
        &mut self,
        pane_id: PaneId,
        preserve_uris: Vec<ScribaUri>,
        preserve_primary: Option<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        self.schedule_sort_inner(pane_id, preserve_uris, preserve_primary, true, cx);
    }

    fn schedule_sort_inner(
        &mut self,
        pane_id: PaneId,
        preserve_uris: Vec<ScribaUri>,
        preserve_primary: Option<ScribaUri>,
        scroll_to_top_on_filter: bool,
        cx: &mut Context<Self>,
    ) {
        let (sort_gen, entries, search_entries, root_uri, sort, filter, picker_filter) = {
            let picker_filter = self.file_chooser.as_ref().map(|fc| {
                (fc.request.directory, fc.active_filter().cloned())
            });
            let pane = self.pane_state_mut(pane_id);
            let sort_gen = pane.next_sort_gen();
            let tab = pane.tab();
            let model = &tab.model;
            (
                sort_gen,
                model.entries.clone(),
                model.search_entries.clone(),
                tab.uri.clone(),
                model.sort,
                model.filter.clone(),
                picker_filter,
            )
        };

        let bg = cx.background_executor().clone();
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let indices = bg
                .spawn(async move {
                    let mut idx =
                        compute_search_indices(&entries, &search_entries, &root_uri, &sort, &filter);
                    if let Some((dirs_only, active_filter)) = picker_filter {
                        let base_len = entries.len();
                        idx.retain(|&raw_ix| {
                            let entry = if raw_ix < base_len {
                                entries.get(raw_ix)
                            } else {
                                search_entries.get(raw_ix - base_len)
                            };
                            let Some(e) = entry else { return false };
                            if e.is_dir_like() {
                                return true;
                            }
                            if dirs_only {
                                return false;
                            }
                            active_filter
                                .as_ref()
                                .is_none_or(|f| f.matches_entry(&e.name, e.mime_type.as_deref()))
                        });
                    }
                    idx
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let cols = view.grid_columns();
                let mut highlighted = false;
                {
                    let pane = view.pane_state_mut(pane_id);
                    if pane.sort_gen != sort_gen {
                        return;
                    }
                    let pending_highlight = pane.pending_highlight_uri.clone();
                    let tab = pane.tab_mut();
                    let existing_primary = tab.model.selected_uri();
                    let existing_uris = tab.model.selected_uris();
                    tab.model.visible_indices = indices;
                    let filtering = !tab.model.filter.query.is_empty();
                    if filtering {
                        let preserved_visible = preserve_primary.as_ref().is_some_and(|uri| {
                            tab.model.visible_indices.iter().any(|&ix| {
                                tab.model
                                    .entry_by_visible_ix(ix)
                                    .is_some_and(|entry| &entry.uri == uri)
                            })
                        });
                        if preserved_visible {
                            if let Some(uri) = preserve_primary {
                                tab.model.select_uri(&uri);
                            }
                        } else if !tab.model.visible_indices.is_empty() {
                            tab.model.select_single(0);
                        } else {
                            tab.model.clear_selection();
                        }
                        if scroll_to_top_on_filter {
                            tab.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                        }
                    } else if !preserve_uris.is_empty() {
                        tab.model
                            .select_uris(&preserve_uris, preserve_primary.as_ref());
                    } else if let Some(uri) = preserve_primary {
                        tab.model.select_uri(&uri);
                    } else if !existing_uris.is_empty() {
                        tab.model
                            .select_uris(&existing_uris, existing_primary.as_ref());
                    } else {
                        tab.model.clear_selection();
                    }

                    if let Some(target) = pending_highlight {
                        if tab.model.selected_uri().as_ref() == Some(&target)
                            && let Some(row) = tab.model.selected_row
                        {
                            let scroll_ix = if tab.view_mode == ViewMode::Grid {
                                row / cols
                            } else {
                                row
                            };
                            tab.scroll_handle
                                .scroll_to_item(scroll_ix, ScrollStrategy::Center);
                            pane.pending_highlight_uri = None;
                            highlighted = true;
                        } else if !tab.model.loading {
                            pane.pending_highlight_uri = None;
                        }
                    }
                }
                if highlighted && pane_id == view.active_pane {
                    view.refresh_preview(cx);
                }
                cx.notify();
            });
        });

        self.pane_state_mut(pane_id).sort_task = Some(task);
    }

    fn persist_sort_spec(&self, spec: SortSpec) {
        let mut cfg = ScribaConfig::load();
        cfg.set_sort_spec(spec);
        let _ = cfg.save();
    }

    pub fn set_sort_field(&mut self, pane_id: PaneId, field: SortField, cx: &mut Context<Self>) {
        let spec = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.set_sort_field(field);
            model.sort
        };
        self.persist_sort_spec(spec);
        self.schedule_sort(pane_id, None, cx);
    }

    pub fn set_sort_spec(
        &mut self,
        pane_id: PaneId,
        field: SortField,
        direction: SortDirection,
        cx: &mut Context<Self>,
    ) {
        let spec = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.set_sort_spec(field, direction);
            model.sort
        };
        self.persist_sort_spec(spec);
        self.schedule_sort(pane_id, None, cx);
    }

    pub fn toggle_directories_first(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let spec = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.toggle_directories_first();
            model.sort
        };
        self.persist_sort_spec(spec);
        self.schedule_sort(pane_id, None, cx);
    }

    pub fn answer_conflict(
        &mut self,
        resolution: ConflictResolution,
        apply_all: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(req) = self.active_conflict.take() {
            let _ = req.reply.try_send((resolution, apply_all));
            cx.notify();
        }
    }

    pub fn open_with_app(&mut self, app_id: String, uri: ScribaUri, cx: &mut Context<Self>) {
        self.open_with_modal = None;
        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop.open_with(&app_id, &[uri], None).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.status_message = Some(format!("Open With failed: {err}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn set_default_and_open(
        &mut self,
        mime: String,
        app_id: String,
        uri: ScribaUri,
        cx: &mut Context<Self>,
    ) {
        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let _ = interop.set_default_app(&mime, &app_id).await;
            let res = interop.open_with(&app_id, &[uri], None).await;
            let _ = this.update(cx, |view, cx| {
                view.open_with_modal = None;
                view.status_message = match res {
                    Ok(()) => Some(format!("Set {app_id} as default for {mime}")),
                    Err(err) => Some(format!("Launch failed: {err}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_bookmark_current(&mut self, cx: &mut Context<Self>) {
        let uri = self.active_pane_state().tab().uri.clone();
        self.toggle_bookmark_uri(uri, cx);
    }

    pub fn toggle_bookmark_uri(&mut self, uri: ScribaUri, cx: &mut Context<Self>) {
        if let Some(pos) = self.bookmarks.iter().position(|b| b.uri == uri) {
            self.bookmarks.remove(pos);
            self.status_message = Some("Removed bookmark".into());
        } else {
            let label = uri.file_name().unwrap_or_else(|| uri.display_path());
            self.bookmarks.push(Bookmark { uri, label });
            self.status_message = Some("Pinned to GTK bookmarks".into());
        }
        let _ = self.services.interop.save_bookmarks(&self.bookmarks);
        cx.notify();
    }

    pub fn extract_archive_entry_public(&mut self, entry: &VfsEntry, cx: &mut Context<Self>) {
        self.extract_archive_entry(entry, cx);
    }

    pub fn active_selected_entries(&self) -> Vec<VfsEntry> {
        let tab = self.active_pane_state().tab();
        if tab.view_mode == ViewMode::Graph
            && let Some(idx) = tab.graph.selected
            && let Some(node) = tab.graph.nodes.get(idx)
        {
            if node.depth == 0 {
                return Vec::new();
            }
            return vec![node.entry.clone()];
        }
        let model = &tab.model;
        let rows: Vec<usize> = if !model.selected_rows.is_empty() {
            let mut v: Vec<usize> = model.selected_rows.iter().copied().collect();
            v.sort_unstable();
            v
        } else {
            model.selected_row.into_iter().collect()
        };
        rows.into_iter()
            .filter_map(|r| model.entry_at(r).cloned())
            .collect()
    }

    pub fn open_with_selected_modal(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.active_selected_entries().into_iter().next() {
            self.open_with_uri_modal(entry.uri, cx);
        }
    }

    pub fn open_with_uri_modal(&mut self, uri: ScribaUri, cx: &mut Context<Self>) {
        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mime = interop
                .detect_mime(&uri)
                .await
                .unwrap_or_else(|_| "application/octet-stream".into());
            let apps = interop.apps_for_mime(&mime).await.unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.open_with_modal = Some(OpenWithState { uri, mime, apps });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn copy_selected_entries(&mut self, cx: &mut Context<Self>) {
        self.write_clipboard(ClipboardAction::Copy, cx);
    }

    pub fn cut_selected_entries(&mut self, cx: &mut Context<Self>) {
        self.write_clipboard(ClipboardAction::Cut, cx);
    }

    pub fn paste_into_active(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        self.paste_into_pane(pane_id, cx);
    }

    pub fn paste_into_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let dest = self.pane_state(pane_id).tab().uri.clone();
        let scheme = dest.scheme();
        if scheme == "gdrive" {
            let interop = self.services.interop.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let res = interop.read_file_clipboard().await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(Some(payload)) => {
                        let sources: Vec<PathBuf> = payload
                            .uris
                            .iter()
                            .filter_map(ScribaUri::to_local_path)
                            .collect();
                        if sources.is_empty() {
                            view.show_toast(
                                "Clipboard has no local files to upload",
                                false,
                                None,
                                Duration::from_secs(3),
                                cx,
                            );
                        } else {
                            view.upload_local_paths_to_gdrive(pane_id, sources, dest.clone(), cx);
                        }
                    }
                    Ok(None) => {
                        view.show_toast(
                            "Clipboard has no files to paste",
                            false,
                            None,
                            Duration::from_secs(3),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Clipboard read failed: {err}"),
                            true,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                });
            })
            .detach();
            return;
        }
        if matches!(scheme, "github" | "trash" | "recent") {
            let msg = match scheme {
                "github" => "GitHub repositories are read-only — paste into a local folder",
                "trash" => "Cannot paste directly into Trash",
                _ => "Cannot paste into Recent",
            };
            self.show_toast(msg, false, None, Duration::from_secs(3), cx);
            return;
        }
        if !dest.is_local_file() && !is_gvfs_writable_scheme(scheme) {
            self.show_toast(
                format!("Cannot paste into {scheme}://"),
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        let interop = self.services.interop.clone();
        let ops = self.services.ops.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop.read_file_clipboard().await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Some(payload)) if !payload.uris.is_empty() => {
                    let count = payload.uris.len();
                    let action = payload.action;
                    let op = match action {
                        ClipboardAction::Copy => FileOperation::Copy {
                            sources: payload.uris,
                            destination_dir: dest.clone(),
                        },
                        ClipboardAction::Cut => FileOperation::Move {
                            sources: payload.uris,
                            destination_dir: dest.clone(),
                        },
                    };
                    ops.enqueue(op);
                    if action == ClipboardAction::Cut {
                        view.cut_uris.clear();
                    }
                    let dest_name = dest.file_name().unwrap_or_else(|| dest.display_path());
                    view.show_toast(
                        format!(
                            "{} {count} item(s) to {dest_name}…",
                            if action == ClipboardAction::Cut {
                                "Moving"
                            } else {
                                "Copying"
                            }
                        ),
                        false,
                        None,
                        Duration::from_secs(3),
                        cx,
                    );
                    cx.notify();
                }
                Ok(_) => {
                    view.show_toast(
                        "Clipboard has no files to paste",
                        false,
                        None,
                        Duration::from_secs(3),
                        cx,
                    );
                }
                Err(err) => {
                    view.show_toast(
                        format!("Clipboard read failed: {err}"),
                        true,
                        None,
                        Duration::from_secs(4),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn trash_selected_entries(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let uris: Vec<ScribaUri> = self
            .active_selected_entries()
            .into_iter()
            .map(|e| e.uri)
            .collect();
        self.trash_uris(pane_id, uris, cx);
    }

    pub fn trash_uris(
        &mut self,
        pane_id: PaneId,
        uris: Vec<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        if uris.is_empty() {
            return;
        }
        let scheme = self.pane_state(pane_id).tab().uri.scheme();
        if scheme == "gdrive" {
            let count = uris.len();
            self.pane_state_mut(pane_id).tab_mut().model.clear_selection();
            cx.notify();
            let gd = self.services.gdrive.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let res = gd.trash_items(&uris).await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(()) => {
                        view.refresh_pane(pane_id, cx);
                        view.refresh_gdrive_quota(cx);
                        view.show_toast(
                            format!("Moved {count} item(s) to Google Drive Trash"),
                            false,
                            None,
                            Duration::from_secs(4),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            format!("Could not trash Drive items: {err}"),
                            true,
                            None,
                            Duration::from_secs(5),
                            cx,
                        );
                    }
                });
            })
            .detach();
            return;
        }
        if scheme == "trash" {
            self.show_toast(
                "Use Shift+Delete to permanently delete from trash",
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        let count = uris.len();
        let single_name = (count == 1).then(|| uris[0].file_name()).flatten();
        let orig_paths: Vec<String> = uris
            .iter()
            .filter_map(|u| u.to_local_path().map(|p| p.to_string_lossy().into_owned()))
            .collect();

        let interop = self.services.interop.clone();
        self.status_message = None;
        self.pane_state_mut(pane_id).tab_mut().model.clear_selection();
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop.trash_files(&uris).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(()) => {
                    view.refresh_pane(pane_id, cx);
                    if view.split_enabled {
                        view.refresh_pane(pane_id.other(), cx);
                    }
                    let msg = match single_name {
                        Some(name) => format!("\u{201C}{name}\u{201D} moved to trash"),
                        None => format!("{count} items moved to trash"),
                    };
                    let undo = (!orig_paths.is_empty()).then_some(orig_paths);
                    view.show_toast(msg, false, undo, Duration::from_secs(5), cx);
                }
                Err(err) => {
                    view.show_toast(
                        format!("Could not move to trash: {err}"),
                        true,
                        None,
                        Duration::from_secs(5),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn delete_permanent_entries(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let uris: Vec<ScribaUri> = self
            .active_selected_entries()
            .into_iter()
            .map(|e| e.uri)
            .collect();
        self.delete_permanent_uris(pane_id, uris, cx);
    }

    pub fn delete_permanent_uris(
        &mut self,
        pane_id: PaneId,
        uris: Vec<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        if uris.is_empty() {
            return;
        }
        let count = uris.len();
        let single_name = (count == 1).then(|| uris[0].file_name()).flatten();
        self.status_message = None;
        self.pane_state_mut(pane_id).tab_mut().model.clear_selection();
        self.services
            .ops
            .enqueue(FileOperation::DeletePermanent { targets: uris });
        let msg = match single_name {
            Some(name) => format!("\u{201C}{name}\u{201D} permanently deleted"),
            None => format!("{count} items permanently deleted"),
        };
        self.show_toast(msg, true, None, Duration::from_secs(4), cx);
    }

    pub fn toggle_hidden_active(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let hidden = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.filter.show_hidden = !model.filter.show_hidden;
            model.filter.show_hidden
        };
        let mut cfg = ScribaConfig::load();
        cfg.show_hidden = hidden;
        let _ = cfg.save();
        self.status_message = Some(if hidden {
            "Showing hidden files".into()
        } else {
            "Hiding dotfiles".into()
        });
        let q = self.pane_state(pane_id).tab().model.filter.query.clone();
        if !q.trim().is_empty() {
            self.update_filter_query(pane_id, q, cx);
        } else {
            self.schedule_sort(pane_id, None, cx);
        }
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.refresh_graph_for_pane(pane_id, cx);
        }
    }

    pub fn open_item_context_menu(
        &mut self,
        pane_id: PaneId,
        row_ix: usize,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_transient_inputs();
        self.active_pane = pane_id;
        let (entry, multi_count) = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            if !model.is_selected(row_ix) {
                model.select_single(row_ix);
            }
            let Some(e) = model.entry_at(row_ix).cloned() else {
                return;
            };
            (e, model.selected_rows.len())
        };
        self.context_menu = Some(ContextMenuState {
            position,
            target: ContextMenuTarget::Item {
                pane_id,
                entry: Box::new(entry),
                multi_count,
            },
        });
        cx.notify();
    }

    pub fn open_item_entry_context_menu(
        &mut self,
        pane_id: PaneId,
        entry: VfsEntry,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_transient_inputs();
        self.active_pane = pane_id;
        self.context_menu = Some(ContextMenuState {
            position,
            target: ContextMenuTarget::Item {
                pane_id,
                entry: Box::new(entry),
                multi_count: 1,
            },
        });
        cx.notify();
    }

    pub fn open_background_context_menu(
        &mut self,
        pane_id: PaneId,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_transient_inputs();
        self.active_pane = pane_id;
        let dir_uri = self.pane_state(pane_id).tab().uri.clone();
        self.context_menu = Some(ContextMenuState {
            position,
            target: ContextMenuTarget::Background { pane_id, dir_uri },
        });
        cx.notify();
    }

    pub fn copy_path_to_clipboard(&mut self, uri: &ScribaUri, cx: &mut Context<Self>) {
        let text = uri
            .to_local_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| uri.to_string());
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        self.show_toast(
            format!("Copied path: {text}"),
            false,
            None,
            Duration::from_secs(3),
            cx,
        );
    }

    pub fn open_in_terminal(&mut self, dir_uri: ScribaUri, cx: &mut Context<Self>) {
        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop.open_in_terminal(&dir_uri).await;
            let _ = this.update(cx, |view, cx| {
                if let Err(err) = res {
                    view.show_toast(
                        format!("Open in terminal failed: {err}"),
                        true,
                        None,
                        Duration::from_secs(4),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn compress_selected(&mut self, format: ArchiveFormat, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let uris: Vec<ScribaUri> = self
            .active_selected_entries()
            .into_iter()
            .map(|e| e.uri)
            .collect();
        self.compress_uris(pane_id, uris, format, cx);
    }

    pub fn compress_uris(
        &mut self,
        pane_id: PaneId,
        uris: Vec<ScribaUri>,
        format: ArchiveFormat,
        cx: &mut Context<Self>,
    ) {
        if uris.is_empty() {
            return;
        }
        if uris.iter().any(|u| !u.is_local_file()) {
            self.show_toast(
                "Only local files can be compressed",
                true,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        let dest_dir = self.pane_state(pane_id).tab().uri.clone();
        let stem = if uris.len() == 1 {
            uris[0].file_name().unwrap_or_else(|| "archive".into())
        } else {
            dest_dir.file_name().unwrap_or_else(|| "archive".into())
        };
        let archive_name = format!("{stem}{}", format.extension());
        let archive_path = dest_dir.join(&archive_name);
        self.services.ops.enqueue(FileOperation::Compress {
            sources: uris,
            archive_path,
            format,
        });
        self.show_toast(
            format!("Compressing to {archive_name}…"),
            false,
            None,
            Duration::from_secs(3),
            cx,
        );
    }

    pub fn handle_external_drop(
        &mut self,
        paths: &gpui::ExternalPaths,
        dest_dir: ScribaUri,
        cx: &mut Context<Self>,
    ) {
        let raw_paths = paths.paths();
        if raw_paths.is_empty() {
            return;
        }
        let scheme = dest_dir.scheme();
        if scheme == "trash" {
            let targets: Vec<ScribaUri> = raw_paths
                .iter()
                .map(|p| ScribaUri::from_local_path(p))
                .collect();
            self.services
                .ops
                .enqueue(FileOperation::Trash { targets });
            self.show_toast("Moved dropped item(s) to Trash", false, None, Duration::from_secs(3), cx);
            return;
        }
        if scheme == "gdrive" {
            self.upload_local_paths_to_gdrive(self.active_pane, raw_paths.to_vec(), dest_dir, cx);
            return;
        }
        if !dest_dir.is_local_file() && !is_gvfs_writable_scheme(scheme) {
            return;
        }
        let sources = validate_external_drop(raw_paths, &dest_dir);
        if sources.is_empty() {
            return;
        }
        let count = sources.len();
        self.services.ops.enqueue(FileOperation::Copy {
            sources,
            destination_dir: dest_dir.clone(),
        });
        let dest_name = dest_dir.file_name().unwrap_or_else(|| dest_dir.display_path());
        self.show_toast(
            format!("Copying {count} item(s) to {dest_name}…"),
            false,
            None,
            Duration::from_secs(3),
            cx,
        );
    }

    pub fn handle_drop_on_unmounted_volume(
        &mut self,
        drag: &DraggedEntries,
        vol_id: String,
        ctrl_held: bool,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) {
        let entries = drag.entries.clone();
        let source_pane = drag.source_pane;
        let source_dir = drag.source_dir.clone();
        let label = drag.label.clone();
        let volumes_svc = self.services.volumes.clone();
        self.show_toast("Mounting drive…", false, None, Duration::from_secs(3), cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = volumes_svc.mount(&vol_id).await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(mount_uri) => {
                    view.refresh_volumes(cx);
                    let synthetic = DraggedEntries {
                        source_pane,
                        source_dir,
                        entries,
                        label,
                    };
                    view.handle_internal_drop(&synthetic, mount_uri, ctrl_held, shift_held, cx);
                }
                Err(err) => {
                    view.show_toast(
                        format!("Could not mount drive for drop: {err}"),
                        true,
                        None,
                        Duration::from_secs(4),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn handle_internal_drop(
        &mut self,
        drag: &DraggedEntries,
        dest_dir: ScribaUri,
        ctrl_held: bool,
        shift_held: bool,
        cx: &mut Context<Self>,
    ) {
        if drag.entries.is_empty() {
            return;
        }
        let scheme = dest_dir.scheme();
        if scheme == "trash" {
            let targets: Vec<ScribaUri> = drag
                .entries
                .iter()
                .map(|(u, _)| u.clone())
                .filter(|u| u.is_local_file())
                .collect();
            if targets.is_empty() {
                return;
            }
            let count = targets.len();
            self.services
                .ops
                .enqueue(FileOperation::Trash { targets });
            self.pane_state_mut(drag.source_pane)
                .tab_mut()
                .model
                .clear_selection();
            self.show_toast(
                format!("Moved {count} item(s) to Trash"),
                false,
                None,
                Duration::from_secs(4),
                cx,
            );
            return;
        }
        if scheme == "gdrive" {
            let local_paths: Vec<PathBuf> = drag
                .entries
                .iter()
                .filter_map(|(u, _)| u.to_local_path())
                .collect();
            if !local_paths.is_empty() {
                self.upload_local_paths_to_gdrive(self.active_pane, local_paths, dest_dir, cx);
            }
            return;
        }
        if matches!(scheme, "github" | "recent") {
            self.show_toast(
                format!("Cannot drop into read-only {scheme}://"),
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        if !dest_dir.is_local_file() && !is_gvfs_writable_scheme(scheme) {
            self.show_toast(
                format!("Cannot drop into {scheme}://"),
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        let sources = validate_internal_drop(&drag.entries, &dest_dir);
        if sources.is_empty() {
            return;
        }
        let copy = if ctrl_held {
            true
        } else if shift_held {
            false
        } else {
            should_default_drop_to_copy(&sources, &dest_dir)
        };
        let count = sources.len();
        let op = if copy {
            FileOperation::Copy {
                sources,
                destination_dir: dest_dir.clone(),
            }
        } else {
            FileOperation::Move {
                sources,
                destination_dir: dest_dir.clone(),
            }
        };
        self.services.ops.enqueue(op);
        self.pane_state_mut(drag.source_pane)
            .tab_mut()
            .model
            .clear_selection();
        let dest_name = dest_dir.file_name().unwrap_or_else(|| dest_dir.display_path());
        self.show_toast(
            if copy {
                format!("Copying {count} item(s) to {dest_name}")
            } else {
                format!("Moving {count} item(s) to {dest_name}")
            },
            false,
            None,
            Duration::from_secs(3),
            cx,
        );
    }

    pub fn open_properties_for_entry(&mut self, entry: VfsEntry, cx: &mut Context<Self>) {
        self.properties_gen = self.properties_gen.wrapping_add(1);
        let gen_id = self.properties_gen;
        let uri = entry.uri.clone();
        let is_dir = entry.is_dir_like();
        let unix_mode = entry.unix_mode;
        self.properties_modal = Some(PropertiesModalState {
            entry,
            mime: None,
            stats: None,
            stats_loading: is_dir && uri.is_local_file(),
            unix_mode,
            error: None,
        });
        cx.notify();

        let interop = self.services.interop.clone();
        let vfs = self.services.vfs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mime = interop.detect_mime(&uri).await.ok();
            let stats = if is_dir && uri.is_local_file() {
                vfs.dir_stats(&uri).await.ok()
            } else {
                None
            };
            let _ = this.update(cx, |view, cx| {
                if view.properties_gen == gen_id
                    && let Some(modal) = &mut view.properties_modal
                {
                    modal.mime = mime;
                    modal.stats = stats;
                    modal.stats_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_properties_for_uri(&mut self, uri: ScribaUri, cx: &mut Context<Self>) {
        let vfs = self.services.vfs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let entry = vfs.stat(&uri).await.unwrap_or_else(|_| VfsEntry {
                uri: uri.clone(),
                name: uri.file_name().unwrap_or_else(|| uri.display_path()),
                display_name: None,
                kind: FileKind::Directory,
                size: 0,
                modified: None,
                accessed: None,
                created: None,
                mime_type: None,
                icon_name: None,
                is_hidden: false,
                is_readable: true,
                is_writable: false,
                unix_mode: None,
                symlink_target: None,
                trash_orig_path: None,
                trash_deleted_at: None,
            });
            let _ = this.update(cx, |view, cx| {
                view.open_properties_for_entry(entry, cx);
            });
        })
        .detach();
    }

    pub fn update_properties_permission_bit(&mut self, bit: u32, cx: &mut Context<Self>) {
        let Some(modal) = &mut self.properties_modal else {
            return;
        };
        let Some(cur_mode) = modal.unix_mode else {
            return;
        };
        let next_mode = toggle_permission_bit(cur_mode, bit);
        let uri = modal.entry.uri.clone();
        self.apply_properties_mode(uri, next_mode, cx);
    }

    pub fn toggle_properties_executable(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.properties_modal else {
            return;
        };
        let Some(cur_mode) = modal.unix_mode else {
            return;
        };
        let next_mode = if (cur_mode & 0o111) != 0 {
            cur_mode & !0o111
        } else {
            cur_mode | 0o111
        };
        let uri = modal.entry.uri.clone();
        self.apply_properties_mode(uri, next_mode, cx);
    }

    fn apply_properties_mode(&mut self, uri: ScribaUri, next_mode: u32, cx: &mut Context<Self>) {
        let vfs = self.services.vfs.clone();
        let pane_id = self.active_pane;
        let gen_id = self.properties_gen;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = vfs.set_permissions(&uri, next_mode & 0o7777).await;
            let _ = this.update(cx, |view, cx| {
                if view.properties_gen != gen_id {
                    return;
                }
                if let Some(modal) = &mut view.properties_modal {
                    match res {
                        Ok(()) => {
                            modal.unix_mode = Some(next_mode);
                            modal.entry.unix_mode = Some(next_mode);
                            modal.error = None;
                            view.refresh_pane(pane_id, cx);
                        }
                        Err(err) => {
                            modal.error = Some(format!("chmod failed: {err}"));
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn extract_archive_entry(&mut self, entry: &VfsEntry, cx: &mut Context<Self>) {
        if entry.uri.scheme() != "file" {
            self.show_toast(
                "Only local archives can be extracted here",
                true,
                None,
                Duration::from_secs(3),
                cx,
            );
            return;
        }
        let dest = entry
            .uri
            .parent()
            .unwrap_or_else(|| self.active_pane_state().tab().uri.clone());
        self.services.ops.enqueue(FileOperation::ExtractArchive {
            archive: entry.uri.clone(),
            destination_dir: dest,
        });
        self.show_toast(
            format!("Extracting {}…", entry.name),
            false,
            None,
            Duration::from_secs(3),
            cx,
        );
    }

    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let tab = self.pane_state(pane_id).tab();
        if tab.view_mode == ViewMode::Graph {
            let Some(idx) = tab.graph.selected else {
                return;
            };
            let Some(node) = tab.graph.nodes.get(idx).cloned() else {
                return;
            };
            if node.depth == 0 {
                if let Some(parent) = tab.uri.parent() {
                    self.navigate_pane(pane_id, parent, true, cx);
                }
                return;
            }
            self.open_entry(pane_id, node.entry, cx);
            return;
        }
        let entry = tab.model.selected_entry().cloned();
        let Some(entry) = entry else {
            return;
        };
        self.open_entry(pane_id, entry, cx);
    }

    pub fn open_entry(&mut self, pane_id: PaneId, entry: VfsEntry, cx: &mut Context<Self>) {
        if entry.is_dir_like() {
            self.navigate_pane(pane_id, entry.uri, true, cx);
        } else if entry.uri.scheme() == "file" && is_archive_filename(&entry.name) {
            self.extract_archive_entry(&entry, cx);
        } else if entry.uri.scheme() == "gdrive" {
            let uri = entry.uri.clone();
            let name = entry.name.clone();
            let gd = self.services.gdrive.clone();
            let interop = self.services.interop.clone();
            self.show_toast(
                format!("Opening {name}…"),
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                match gd.materialize_for_open(&uri).await {
                    Ok(Some(local_path)) => {
                        let open_res = interop
                            .open_default(&[ScribaUri::from_local_path(&local_path)], None)
                            .await;
                        let _ = this.update(cx, |view, cx| {
                            if let Err(err) = open_res {
                                view.show_toast(
                                    format!("Failed to open {name}: {err}"),
                                    true,
                                    None,
                                    Duration::from_secs(4),
                                    cx,
                                );
                            }
                            cx.notify();
                        });
                    }
                    Ok(None) => {
                        let url = gd.web_url(&uri);
                        let _ = this.update(cx, |view, cx| {
                            view.open_url_external(&url, cx);
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |view, cx| {
                            view.show_toast(
                                format!("Google Drive open failed: {err}"),
                                true,
                                None,
                                Duration::from_secs(4),
                                cx,
                            );
                        });
                    }
                }
            })
            .detach();
        } else if entry.uri.scheme() == "github" {
            let uri = entry.uri.clone();
            let name = entry.name.clone();
            let gh = self.services.github.clone();
            let interop = self.services.interop.clone();
            self.show_toast(
                format!("Downloading {name}…"),
                false,
                None,
                Duration::from_secs(3),
                cx,
            );
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let res = gh.materialize_file(&uri).await;
                match res {
                    Ok(local_path) => {
                        let open_res = interop
                            .open_default(&[ScribaUri::from_local_path(&local_path)], None)
                            .await;
                        let _ = this.update(cx, |view, cx| {
                            match open_res {
                                Ok(()) => view.status_message = Some(format!("Opened {name}")),
                                Err(err) => {
                                    view.show_toast(
                                        format!("Failed to open {name}: {err}"),
                                        true,
                                        None,
                                        Duration::from_secs(4),
                                        cx,
                                    );
                                }
                            }
                            cx.notify();
                        });
                    }
                    Err(err) => {
                        let _ = this.update(cx, |view, cx| {
                            view.show_toast(
                                format!("Download failed: {err}"),
                                true,
                                None,
                                Duration::from_secs(4),
                                cx,
                            );
                        });
                    }
                }
            })
            .detach();
        } else {
            let uri = entry.uri.clone();
            let name = entry.name.clone();
            let interop = self.services.interop.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let res = interop.open_default(&[uri], None).await;
                let _ = this.update(cx, |view, cx| {
                    view.status_message = match res {
                        Ok(()) => Some(format!("Opened {name}")),
                        Err(err) => Some(format!("Failed to open {name}: {err}")),
                    };
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn move_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let cols = self.grid_columns();
        let tab = self.pane_state_mut(pane_id).tab_mut();
        let len = tab.model.visible_indices.len();
        if len == 0 {
            return;
        }
        let next = match tab.model.selected_row {
            None if delta > 0 => 0,
            None => len - 1,
            Some(current) => (current as isize + delta).clamp(0, (len - 1) as isize) as usize,
        };
        if extend {
            tab.model.select_range_to(next);
        } else {
            tab.model.select_single(next);
        }
        let scroll_ix = if tab.view_mode == ViewMode::Grid {
            next / cols
        } else {
            next
        };
        tab.scroll_handle
            .scroll_to_item(scroll_ix, ScrollStrategy::Nearest);
        self.refresh_preview(cx);
        cx.notify();
    }

    fn move_vertical(&mut self, dir: isize, extend: bool, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let view_mode = self.pane_state_mut(pane_id).tab().view_mode;
        if view_mode != ViewMode::Grid {
            self.move_selection(dir, extend, cx);
            return;
        }
        let cols = self.grid_columns();
        let tab = self.pane_state_mut(pane_id).tab_mut();
        let len = tab.model.visible_indices.len();
        if len == 0 {
            return;
        }
        let next = match tab.model.selected_row {
            None if dir > 0 => 0,
            None => len - 1,
            Some(cur) if dir > 0 => {
                if cur / cols < (len - 1) / cols {
                    (cur + cols).min(len - 1)
                } else {
                    return;
                }
            }
            Some(cur) => {
                if cur >= cols {
                    cur - cols
                } else {
                    return;
                }
            }
        };
        if extend {
            tab.model.select_range_to(next);
        } else {
            tab.model.select_single(next);
        }
        tab.scroll_handle
            .scroll_to_item(next / cols, ScrollStrategy::Nearest);
        self.refresh_preview(cx);
        cx.notify();
    }

    fn jump_to(&mut self, index: usize, cx: &mut Context<Self>) {
        let cols = self.grid_columns();
        let tab = self.pane_state_mut(self.active_pane).tab_mut();
        let len = tab.model.visible_indices.len();
        if len == 0 {
            return;
        }
        let target = index.min(len - 1);
        tab.model.select_single(target);
        let scroll_ix = if tab.view_mode == ViewMode::Grid {
            target / cols
        } else {
            target
        };
        tab.scroll_handle
            .scroll_to_item(scroll_ix, ScrollStrategy::Nearest);
        self.refresh_preview(cx);
        cx.notify();
    }

    fn go_parent(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let current_uri = self.pane_state(pane_id).tab().uri.clone();
        if let Some(parent) = current_uri.parent() {
            self.navigate_pane(pane_id, parent, true, cx);
        }
    }

    fn write_clipboard(&mut self, action: ClipboardAction, cx: &mut Context<Self>) {
        let entries = self.active_selected_entries();
        self.write_clipboard_entries(action, entries, cx);
    }

    pub fn write_clipboard_entries(
        &mut self,
        action: ClipboardAction,
        entries: Vec<VfsEntry>,
        cx: &mut Context<Self>,
    ) {
        let items: Vec<(ScribaUri, bool, String)> = entries
            .into_iter()
            .map(|e| (e.uri.clone(), e.is_dir_like(), e.name))
            .collect();
        if items.is_empty() {
            return;
        }
        let has_gdrive = items.iter().any(|(u, _, _)| u.scheme() == "gdrive");
        if has_gdrive {
            if action == ClipboardAction::Cut {
                self.show_toast(
                    "Use Ctrl+C to copy from Google Drive (Cut is not supported)",
                    false,
                    None,
                    Duration::from_secs(3),
                    cx,
                );
                return;
            }
            self.cut_uris.clear();
            let count = items.len();
            self.show_toast(
                format!("Copying {count} item(s) from Google Drive…"),
                false,
                None,
                Duration::from_secs(4),
                cx,
            );
            let gd = self.services.gdrive.clone();
            let interop = self.services.interop.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let mut local_uris = Vec::new();
                for (uri, is_dir, _) in items {
                    match gd.materialize_for_copy(&uri, is_dir).await {
                        Ok(path) => local_uris.push(ScribaUri::from_local_path(&path)),
                        Err(err) => {
                            let _ = this.update(cx, |view, cx| {
                                view.show_toast(
                                    format!("Copy failed: {err}"),
                                    true,
                                    None,
                                    Duration::from_secs(4),
                                    cx,
                                );
                            });
                            return;
                        }
                    }
                }
                let payload = FileClipboardPayload {
                    action: ClipboardAction::Copy,
                    uris: local_uris,
                };
                let res = interop.write_file_clipboard(&payload).await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(()) => view.show_toast(
                        format!("Copied {count} item(s) from Google Drive"),
                        false,
                        None,
                        Duration::from_secs(3),
                        cx,
                    ),
                    Err(err) => view.show_toast(
                        format!("Clipboard write failed: {err}"),
                        true,
                        None,
                        Duration::from_secs(4),
                        cx,
                    ),
                });
            })
            .detach();
            return;
        }
        let has_github = items.iter().any(|(u, _, _)| u.scheme() == "github");
        if has_github {
            if action == ClipboardAction::Cut {
                self.show_toast(
                    "GitHub repositories are read-only — use Ctrl+C to copy",
                    false,
                    None,
                    Duration::from_secs(3),
                    cx,
                );
                return;
            }
            self.cut_uris.clear();
            let count = items.len();
            let label = if count == 1 {
                format!("\"{}\"", items[0].2)
            } else {
                format!("{count} items")
            };
            self.show_toast(
                format!("Copying {label} from GitHub…"),
                false,
                None,
                Duration::from_secs(4),
                cx,
            );
            let gh = self.services.github.clone();
            let interop = self.services.interop.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let mut local_uris = Vec::with_capacity(items.len());
                for (uri, is_dir, _) in items {
                    if uri.scheme() == "github" {
                        match gh.materialize_for_copy(&uri, is_dir).await {
                            Ok(path) => local_uris.push(ScribaUri::from_local_path(&path)),
                            Err(err) => {
                                let _ = this.update(cx, |view, cx| {
                                    view.show_toast(
                                        format!("Copy from GitHub failed: {err}"),
                                        true,
                                        None,
                                        Duration::from_secs(5),
                                        cx,
                                    );
                                });
                                return;
                            }
                        }
                    } else {
                        local_uris.push(uri);
                    }
                }
                let payload = FileClipboardPayload {
                    action: ClipboardAction::Copy,
                    uris: local_uris,
                };
                let res = interop.write_file_clipboard(&payload).await;
                let _ = this.update(cx, |view, cx| match res {
                    Ok(()) => view.show_toast(
                        format!("Copied {label} from GitHub — ready to Ctrl+V"),
                        false,
                        None,
                        Duration::from_secs(3),
                        cx,
                    ),
                    Err(err) => view.show_toast(
                        format!("Clipboard error: {err}"),
                        true,
                        None,
                        Duration::from_secs(5),
                        cx,
                    ),
                });
            })
            .detach();
            cx.notify();
            return;
        }

        let uris: Vec<ScribaUri> = items.into_iter().map(|(u, _, _)| u).collect();
        if action == ClipboardAction::Cut {
            self.cut_uris = uris.iter().cloned().collect();
        } else {
            self.cut_uris.clear();
        }
        let payload = FileClipboardPayload {
            action,
            uris: uris.clone(),
        };
        let count = uris.len();
        let verb = if action == ClipboardAction::Cut {
            "Cut"
        } else {
            "Copied"
        };
        let interop = self.services.interop.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = interop.write_file_clipboard(&payload).await;
            let _ = this.update(cx, |view, cx| {
                view.status_message = match res {
                    Ok(()) => Some(format!("{verb} {count} item(s) to clipboard")),
                    Err(err) => Some(format!("Clipboard error: {err}")),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn commit_input(&mut self, cx: &mut Context<Self>) {
        // Validate modal name dialogs before consuming input_mode so Enter on an invalid name
        // keeps the dialog open with its inline error message.
        match &self.input_mode {
            InputMode::NewFolder(edit) => {
                let name = edit.text.trim();
                let duplicate = self
                    .active_pane_state()
                    .tab()
                    .model
                    .entries
                    .iter()
                    .any(|e| e.name == name);
                if name.is_empty() || name.contains('/') || duplicate {
                    cx.notify();
                    return;
                }
            }
            InputMode::NewFile(edit) => {
                let name = edit.text.trim();
                let duplicate = self
                    .active_pane_state()
                    .tab()
                    .model
                    .entries
                    .iter()
                    .any(|e| e.name == name);
                if name.is_empty() || name.contains('/') || duplicate {
                    cx.notify();
                    return;
                }
            }
            InputMode::Rename { target, edit } => {
                let name = edit.text.trim();
                let unchanged = target.file_name().as_deref() == Some(name);
                let duplicate = !unchanged
                    && self
                        .active_pane_state()
                        .tab()
                        .model
                        .entries
                        .iter()
                        .any(|e| e.name == name);
                if name.is_empty() || name.contains('/') || duplicate {
                    cx.notify();
                    return;
                }
            }
            _ => {}
        }

        let mode = std::mem::replace(&mut self.input_mode, InputMode::None);
        let pane_id = self.active_pane;
        match mode {
            InputMode::None => {}
            InputMode::Filter { .. } => cx.notify(),
            InputMode::PathEdit(edit) => match ScribaUri::parse(&edit.text) {
                Ok(uri) => self.navigate_pane(pane_id, uri, true, cx),
                Err(err) => {
                    self.status_message = Some(format!("Invalid path: {err}"));
                    cx.notify();
                }
            },
            InputMode::NewFolder(edit) => {
                let name = edit.text.trim().to_string();
                if name.is_empty() {
                    cx.notify();
                    return;
                }
                let target = self.pane_state(pane_id).tab().uri.join(&name);
                let vfs = self.services.vfs.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let res = vfs.create_dir(&target, false).await;
                    let _ = this.update(cx, |view, cx| {
                        match res {
                            Ok(()) => {
                                view.pane_state_mut(pane_id).pending_highlight_uri =
                                    Some(target.clone());
                                view.status_message = Some(format!("Created folder '{name}'"));
                                view.refresh_pane(pane_id, cx);
                            }
                            Err(err) => {
                                view.status_message = Some(format!("Create folder failed: {err}"));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            InputMode::NewFile(edit) => {
                let name = edit.text.trim().to_string();
                if name.is_empty() {
                    cx.notify();
                    return;
                }
                let target = self.pane_state(pane_id).tab().uri.join(&name);
                let vfs = self.services.vfs.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let res = vfs.create_file(&target).await;
                    let _ = this.update(cx, |view, cx| {
                        match res {
                            Ok(()) => {
                                view.pane_state_mut(pane_id).pending_highlight_uri =
                                    Some(target.clone());
                                view.status_message = Some(format!("Created file '{name}'"));
                                view.refresh_pane(pane_id, cx);
                            }
                            Err(err) => {
                                view.status_message = Some(format!("Create file failed: {err}"));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            InputMode::Rename { target, edit } => {
                let name = edit.text.trim().to_string();
                if name.is_empty() {
                    cx.notify();
                    return;
                }
                let Some(parent) = target.parent() else {
                    cx.notify();
                    return;
                };
                let dest = parent.join(&name);
                let vfs = self.services.vfs.clone();
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let res = vfs.rename(&target, &dest).await;
                    let _ = this.update(cx, |view, cx| {
                        match res {
                            Ok(()) => {
                                view.pane_state_mut(pane_id).pending_highlight_uri =
                                    Some(dest.clone());
                                view.status_message = Some(format!("Renamed to '{name}'"));
                                view.refresh_pane(pane_id, cx);
                            }
                            Err(err) => {
                                view.status_message = Some(format!("Rename failed: {err}"));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn on_input_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
        if self.github_login_modal.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    self.github_login_modal = None;
                    cx.notify();
                }
                "enter" => self.github_sign_in_token(cx),
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                        && let Some(m) = &mut self.github_login_modal
                    {
                        m.token_buf.push_str(text.trim());
                        cx.notify();
                    }
                }
                "u" if mods.control => {
                    if let Some(m) = &mut self.github_login_modal {
                        m.token_buf.clear();
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(m) = &mut self.github_login_modal {
                        m.token_buf.pop();
                        cx.notify();
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(m) = &mut self.github_login_modal
                    {
                        m.token_buf.push_str(ch);
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.gdrive_login_modal.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => self.close_gdrive_login_modal(cx),
                "tab" => {
                    if let Some(m) = &mut self.gdrive_login_modal {
                        m.active_field = match m.active_field {
                            GDriveLoginField::ClientId => GDriveLoginField::ClientSecret,
                            GDriveLoginField::ClientSecret => GDriveLoginField::AccessToken,
                            GDriveLoginField::AccessToken => GDriveLoginField::ClientId,
                        };
                        cx.notify();
                    }
                }
                "enter" => {
                    let field = self
                        .gdrive_login_modal
                        .as_ref()
                        .map(|m| m.active_field);
                    if field == Some(GDriveLoginField::AccessToken) {
                        self.gdrive_sign_in_token(cx);
                    } else {
                        self.gdrive_sign_in_oauth(cx);
                    }
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                        && let Some(m) = &mut self.gdrive_login_modal
                    {
                        let trimmed = text.trim();
                        if trimmed.starts_with('{')
                            && let Some(cid) = extract_json_string_field(trimmed, "client_id")
                        {
                            m.client_id_buf = cid;
                            if let Some(sec) =
                                extract_json_string_field(trimmed, "client_secret")
                            {
                                m.client_secret_buf = sec;
                            }
                            m.error = None;
                        } else {
                            match m.active_field {
                                GDriveLoginField::ClientId => m.client_id_buf.push_str(trimmed),
                                GDriveLoginField::ClientSecret => {
                                    m.client_secret_buf.push_str(trimmed)
                                }
                                GDriveLoginField::AccessToken => m.token_buf.push_str(trimmed),
                            }
                        }
                        cx.notify();
                    }
                }
                "u" if mods.control => {
                    if let Some(m) = &mut self.gdrive_login_modal {
                        match m.active_field {
                            GDriveLoginField::ClientId => m.client_id_buf.clear(),
                            GDriveLoginField::ClientSecret => m.client_secret_buf.clear(),
                            GDriveLoginField::AccessToken => m.token_buf.clear(),
                        }
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(m) = &mut self.gdrive_login_modal {
                        match m.active_field {
                            GDriveLoginField::ClientId => {
                                m.client_id_buf.pop();
                            }
                            GDriveLoginField::ClientSecret => {
                                m.client_secret_buf.pop();
                            }
                            GDriveLoginField::AccessToken => {
                                m.token_buf.pop();
                            }
                        }
                        cx.notify();
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(m) = &mut self.gdrive_login_modal
                    {
                        match m.active_field {
                            GDriveLoginField::ClientId => m.client_id_buf.push_str(ch),
                            GDriveLoginField::ClientSecret => m.client_secret_buf.push_str(ch),
                            GDriveLoginField::AccessToken => m.token_buf.push_str(ch),
                        }
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.github_clone_modal.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    if self.github_clone_modal.as_ref().is_some_and(|m| !m.cloning) {
                        self.github_clone_modal = None;
                        cx.notify();
                    }
                }
                "enter" => self.submit_github_clone(cx),
                "tab" => {
                    if let Some(m) = &mut self.github_clone_modal
                        && !m.cloning
                        && m.subpath.is_some()
                    {
                        m.scope = match m.scope {
                            CloneScope::Partial => CloneScope::Full,
                            CloneScope::Full => CloneScope::Partial,
                        };
                        cx.notify();
                    }
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                        && let Some(m) = &mut self.github_clone_modal
                    {
                        m.dest_buf.push_str(text.trim());
                        cx.notify();
                    }
                }
                "u" if mods.control => {
                    if let Some(m) = &mut self.github_clone_modal {
                        m.dest_buf.clear();
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(m) = &mut self.github_clone_modal {
                        m.dest_buf.pop();
                        cx.notify();
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(m) = &mut self.github_clone_modal
                    {
                        m.dest_buf.push_str(ch);
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self
            .file_chooser
            .as_ref()
            .is_some_and(|fc| fc.editing_filename && fc.request.kind == FileChooserKind::SaveFile)
            && !self.input_mode.is_active()
            && self.fuzzy_finder.is_none()
            && self.command_palette.is_none()
        {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    if let Some(fc) = &mut self.file_chooser {
                        if fc.confirm_overwrite.is_some() {
                            fc.confirm_overwrite = None;
                            cx.notify();
                        } else {
                            fc.editing_filename = false;
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    self.confirm_file_chooser(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.filename_buf.pop();
                        fc.confirm_overwrite = None;
                        fc.error_message = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "u" if mods.control => {
                    if let Some(fc) = &mut self.file_chooser {
                        fc.filename_buf.clear();
                        fc.confirm_overwrite = None;
                        fc.error_message = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                        && let Some(fc) = &mut self.file_chooser
                    {
                        let clean = text.replace(['\r', '\n', '/'], "");
                        fc.filename_buf.push_str(&clean);
                        fc.confirm_overwrite = None;
                        fc.error_message = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(fc) = &mut self.file_chooser
                    {
                        if ch != "/" {
                            fc.filename_buf.push_str(ch);
                            fc.confirm_overwrite = None;
                            fc.error_message = None;
                            cx.notify();
                        }
                        cx.stop_propagation();
                        return;
                    }
                }
                _ => {}
            }
        }
        if self.fuzzy_finder.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    self.fuzzy_finder = None;
                    cx.notify();
                }
                "down" => {
                    if let Some(st) = &mut self.fuzzy_finder {
                        let max = st.matches.len().saturating_sub(1);
                        st.selected = (st.selected + 1).min(max);
                        cx.notify();
                    }
                }
                "up" => {
                    if let Some(st) = &mut self.fuzzy_finder {
                        st.selected = st.selected.saturating_sub(1);
                        cx.notify();
                    }
                }
                "enter" => {
                    let chosen = self
                        .fuzzy_finder
                        .as_ref()
                        .and_then(|st| st.matches.get(st.selected).cloned());
                    if let Some(m) = chosen {
                        self.accept_fuzzy_match(m.uri, m.is_dir, cx);
                    } else {
                        self.fuzzy_finder = None;
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(st) = &mut self.fuzzy_finder {
                        st.query.pop();
                        self.update_fuzzy_results(cx);
                    }
                }
                "u" if mods.control => {
                    if let Some(st) = &mut self.fuzzy_finder {
                        st.query.clear();
                        self.update_fuzzy_results(cx);
                    }
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean: String =
                            text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
                        if !clean.is_empty()
                            && let Some(st) = &mut self.fuzzy_finder
                        {
                            st.query.push_str(&clean);
                            self.update_fuzzy_results(cx);
                        }
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(st) = &mut self.fuzzy_finder
                    {
                        st.query.push_str(ch);
                        self.update_fuzzy_results(cx);
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.command_palette.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    self.command_palette = None;
                    cx.notify();
                }
                "down" => {
                    if let Some(st) = &mut self.command_palette {
                        let max = st.filtered().len().saturating_sub(1);
                        st.selected = (st.selected + 1).min(max);
                        cx.notify();
                    }
                }
                "up" => {
                    if let Some(st) = &mut self.command_palette {
                        st.selected = st.selected.saturating_sub(1);
                        cx.notify();
                    }
                }
                "enter" => {
                    let chosen = self
                        .command_palette
                        .as_ref()
                        .and_then(|st| st.filtered().get(st.selected).copied());
                    self.command_palette = None;
                    if let Some(cmd) = chosen {
                        self.run_palette_command(cmd.id, window, cx);
                    } else {
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(st) = &mut self.command_palette {
                        st.query.pop();
                        st.selected = 0;
                        cx.notify();
                    }
                }
                "u" if mods.control => {
                    if let Some(st) = &mut self.command_palette {
                        st.query.clear();
                        st.selected = 0;
                        cx.notify();
                    }
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean: String =
                            text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
                        if !clean.is_empty()
                            && let Some(st) = &mut self.command_palette
                        {
                            st.query.push_str(&clean);
                            st.selected = 0;
                            cx.notify();
                        }
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                        && let Some(st) = &mut self.command_palette
                    {
                        st.query.push_str(ch);
                        st.selected = 0;
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.auth_modal.is_some() {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => self.cancel_auth_modal(cx),
                "enter" => self.submit_auth_modal(cx),
                "tab" => {
                    if let Some(modal) = &mut self.auth_modal
                        && modal.needs_username
                    {
                        modal.editing_username = !modal.editing_username;
                        cx.notify();
                    }
                }
                "backspace" => {
                    if let Some(modal) = &mut self.auth_modal {
                        if modal.editing_username {
                            modal.username_buf.pop();
                        } else {
                            modal.password_buf.pop();
                        }
                        cx.notify();
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && let Some(modal) = &mut self.auth_modal
                    {
                        if modal.editing_username {
                            modal.username_buf.push_str(ch);
                        } else {
                            modal.password_buf.push_str(ch);
                        }
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        let git_panel_active = self.git_panel_visible && self.git_snapshot.is_some();
        if git_panel_active && self.git_panel.branch_picker_open {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    self.git_panel.branch_picker_open = false;
                    self.git_panel.branch_query.clear();
                    self.git_panel.branch_selected = 0;
                    cx.notify();
                }
                "enter" => {
                    self.git_confirm_branch_query(cx);
                }
                "up" => {
                    let count = crate::views::git_panel::branch_picker_items(
                        &self.git_panel.branches,
                        &self.git_panel.branch_query,
                    )
                    .len();
                    if count > 0 {
                        let cur = self.git_panel.branch_selected.min(count - 1);
                        self.git_panel.branch_selected = cur.saturating_sub(1);
                        cx.notify();
                    }
                }
                "down" => {
                    let count = crate::views::git_panel::branch_picker_items(
                        &self.git_panel.branches,
                        &self.git_panel.branch_query,
                    )
                    .len();
                    if count > 0 {
                        let cur = self.git_panel.branch_selected.min(count - 1);
                        self.git_panel.branch_selected = (cur + 1).min(count - 1);
                        cx.notify();
                    }
                }
                "backspace" => {
                    self.git_panel.branch_query.pop();
                    self.git_panel.branch_selected = 0;
                    cx.notify();
                }
                "u" if mods.control => {
                    self.git_panel.branch_query.clear();
                    self.git_panel.branch_selected = 0;
                    cx.notify();
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean = text.replace(['\r', '\n'], "");
                        if !clean.is_empty() {
                            self.git_panel.branch_query.push_str(&clean);
                            self.git_panel.branch_selected = 0;
                            cx.notify();
                        }
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                    {
                        self.git_panel.branch_query.push_str(ch);
                        self.git_panel.branch_selected = 0;
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if git_panel_active && self.git_panel.editing_commit {
            let key = ev.keystroke.key.as_str();
            let mods = ev.keystroke.modifiers;
            match key {
                "escape" => {
                    self.git_panel.editing_commit = false;
                    cx.notify();
                }
                "enter" if mods.control => {
                    self.git_commit(cx);
                }
                "backspace" => {
                    self.git_panel.commit_message.pop();
                    cx.notify();
                }
                "u" if mods.control => {
                    self.git_panel.commit_message.clear();
                    cx.notify();
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                        if !clean.is_empty() {
                            self.git_panel.commit_message.push_str(&clean);
                            cx.notify();
                        }
                    }
                }
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                    {
                        self.git_panel.commit_message.push_str(ch);
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if !self.input_mode.is_active() {
            if !self.menu_open
                && !self.sort_menu_open
                && self.open_with_modal.is_none()
                && self.active_conflict.is_none()
            {
                let key = ev.keystroke.key.as_str();
                let mods = ev.keystroke.modifiers;
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && !matches!(key, "space" | "enter" | "escape" | "tab" | "backspace")
                    && let Some(ch) = &ev.keystroke.key_char
                    && !ch.is_empty()
                    && !ch.chars().all(|c| c.is_control())
                {
                    let q = ch.clone();
                    self.input_mode = InputMode::Filter { buffer: q.clone() };
                    self.update_filter_query(self.active_pane, q, cx);
                    cx.stop_propagation();
                }
            }
            return;
        }
        let key = ev.keystroke.key.as_str();
        let mods = ev.keystroke.modifiers;

        if key == "escape" {
            if self.menu_open || self.sort_menu_open {
                self.menu_open = false;
                self.sort_menu_open = false;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if matches!(self.input_mode, InputMode::Filter { .. }) {
                self.update_filter_query(self.active_pane, String::new(), cx);
            }
            self.input_mode = InputMode::None;
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if let Some(edit) = self.input_mode.text_edit_mut() {
            match key {
                "enter" => self.commit_input(cx),
                "left" => {
                    edit.move_left(mods.shift, mods.control);
                    cx.notify();
                }
                "right" => {
                    edit.move_right(mods.shift, mods.control);
                    cx.notify();
                }
                "home" => {
                    edit.move_home(mods.shift);
                    cx.notify();
                }
                "end" => {
                    edit.move_end(mods.shift);
                    cx.notify();
                }
                "backspace" => {
                    edit.backspace(mods.control);
                    cx.notify();
                }
                "delete" => {
                    edit.delete_forward(mods.control);
                    cx.notify();
                }
                "a" if mods.control => {
                    edit.select_all();
                    cx.notify();
                }
                "c" if mods.control => {
                    if let Some(sel) = edit.selected_text().map(str::to_string) {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(sel));
                    }
                }
                "x" if mods.control => {
                    if let Some(sel) = edit.cut_selection() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(sel));
                        cx.notify();
                    }
                }
                "v" if mods.control => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
                        if !clean.is_empty()
                            && let Some(edit) = self.input_mode.text_edit_mut()
                        {
                            edit.insert_str(&clean);
                            cx.notify();
                        }
                    }
                }
                "u" if mods.control => {
                    edit.clear();
                    cx.notify();
                }
                "up" | "down" => {}
                _ if !mods.control && !mods.alt && !mods.platform => {
                    if let Some(ch) = &ev.keystroke.key_char
                        && !ch.is_empty()
                        && !ch.chars().all(|c| c.is_control())
                    {
                        edit.insert_str(ch);
                        cx.notify();
                    }
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }

        match key {
            "down" if matches!(self.input_mode, InputMode::Filter { .. }) => {
                self.move_vertical(1, false, cx);
                cx.stop_propagation();
            }
            "up" if matches!(self.input_mode, InputMode::Filter { .. }) => {
                self.move_vertical(-1, false, cx);
                cx.stop_propagation();
            }
            "right" if matches!(self.input_mode, InputMode::Filter { .. }) => {
                if self.active_pane_state().tab().view_mode == ViewMode::Grid {
                    self.move_selection(1, false, cx);
                } else {
                    self.open_selected(cx);
                }
                cx.stop_propagation();
            }
            "left" if matches!(self.input_mode, InputMode::Filter { .. }) => {
                if self.active_pane_state().tab().view_mode == ViewMode::Grid {
                    self.move_selection(-1, false, cx);
                }
                cx.stop_propagation();
            }
            "enter" => {
                if matches!(self.input_mode, InputMode::Filter { .. }) {
                    self.open_selected(cx);
                } else {
                    self.commit_input(cx);
                }
                cx.stop_propagation();
            }
            "backspace" => {
                if let Some(buf) = self.input_mode.buffer_mut() {
                    buf.pop();
                    if let InputMode::Filter { buffer } = &self.input_mode {
                        let q = buffer.clone();
                        let empty = q.is_empty();
                        if empty {
                            self.input_mode = InputMode::None;
                        }
                        self.update_filter_query(self.active_pane, q, cx);
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "u" if mods.control => {
                if let Some(buf) = self.input_mode.buffer_mut() {
                    buf.clear();
                    if matches!(self.input_mode, InputMode::Filter { .. }) {
                        self.input_mode = InputMode::None;
                        self.update_filter_query(self.active_pane, String::new(), cx);
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "v" if mods.control && matches!(self.input_mode, InputMode::Filter { .. }) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let clean: String =
                        text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
                    if !clean.is_empty()
                        && let InputMode::Filter { buffer } = &mut self.input_mode
                    {
                        buffer.push_str(&clean);
                        let q = buffer.clone();
                        self.update_filter_query(self.active_pane, q, cx);
                        cx.notify();
                    }
                }
                cx.stop_propagation();
            }
            _ => {
                if !mods.control
                    && !mods.alt
                    && !mods.platform
                    && let Some(ch) = &ev.keystroke.key_char
                    && !ch.is_empty()
                {
                    if let Some(buf) = self.input_mode.buffer_mut() {
                        buf.push_str(ch);
                        if let InputMode::Filter { buffer } = &self.input_mode {
                            let q = buffer.clone();
                            self.update_filter_query(self.active_pane, q, cx);
                        }
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }
        }
    }

    // ---- Action handlers ----

    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, cx);
    }

    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, cx);
    }

    fn on_move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_pane_state().tab().view_mode == ViewMode::Grid {
            self.move_selection(-1, false, cx);
        } else {
            self.go_parent(cx);
        }
    }

    fn on_move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_pane_state().tab().view_mode == ViewMode::Grid {
            self.move_selection(1, false, cx);
        } else {
            self.open_selected(cx);
        }
    }

    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_pane_state().tab().view_mode == ViewMode::Grid {
            self.move_selection(-1, true, cx);
        }
    }

    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_pane_state().tab().view_mode == ViewMode::Grid {
            self.move_selection(1, true, cx);
        }
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.pane_state_mut(self.active_pane)
            .tab_mut()
            .model
            .select_all();
        cx.notify();
    }

    fn on_toggle_select(&mut self, _: &ToggleSelect, _: &mut Window, cx: &mut Context<Self>) {
        let model = &mut self.pane_state_mut(self.active_pane).tab_mut().model;
        if let Some(row) = model.selected_row {
            model.toggle_row(row);
            cx.notify();
        }
    }

    fn on_jump_top(&mut self, _: &JumpTop, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to(0, cx);
    }

    fn on_jump_bottom(&mut self, _: &JumpBottom, _: &mut Window, cx: &mut Context<Self>) {
        let len = self.active_pane_state().tab().model.visible_indices.len();
        self.jump_to(len.saturating_sub(1), cx);
    }

    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-(PAGE_STEP as isize), false, cx);
    }

    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(PAGE_STEP as isize, false, cx);
    }

    fn on_open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            self.confirm_file_chooser(window, cx);
        } else {
            self.open_selected(cx);
        }
    }

    fn on_open_with_modal(&mut self, _: &OpenWithModal, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.active_selected_entries().into_iter().next() {
            self.open_with_uri_modal(entry.uri, cx);
        }
    }

    fn on_go_parent(&mut self, _: &GoParent, _: &mut Window, cx: &mut Context<Self>) {
        self.go_parent(cx);
    }

    fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        let cleared = self.clear_path_edit();
        let pane_id = self.active_pane;
        let next = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let prev = tab.back_stack.pop();
            if prev.is_some() {
                let current = tab.uri.clone();
                tab.forward_stack.push(current);
            }
            prev
        };
        if let Some(uri) = next {
            self.navigate_pane(pane_id, uri, false, cx);
        } else if cleared {
            cx.notify();
        }
    }

    fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
        let cleared = self.clear_path_edit();
        let pane_id = self.active_pane;
        let next = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let fwd = tab.forward_stack.pop();
            if fwd.is_some() {
                let current = tab.uri.clone();
                tab.back_stack.push(current);
            }
            fwd
        };
        if let Some(uri) = next {
            self.navigate_pane(pane_id, uri, false, cx);
        } else if cleared {
            cx.notify();
        }
    }

    fn on_toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let hidden = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.filter.show_hidden = !model.filter.show_hidden;
            model.filter.show_hidden
        };
        let mut cfg = ScribaConfig::load();
        cfg.show_hidden = hidden;
        let _ = cfg.save();
        self.status_message = Some(if hidden {
            "Showing hidden files".into()
        } else {
            "Hiding dotfiles".into()
        });
        let q = self.pane_state(pane_id).tab().model.filter.query.clone();
        if !q.trim().is_empty() {
            self.update_filter_query(pane_id, q, cx);
        } else {
            self.schedule_sort(pane_id, None, cx);
        }
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.refresh_graph_for_pane(pane_id, cx);
        }
    }

    fn on_toggle_split(&mut self, _: &ToggleSplitPane, _: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            return;
        }
        self.clear_path_edit();
        self.split_enabled = !self.split_enabled;
        if self.split_enabled && self.right_pane.tab().model.entries.is_empty() {
            let uri = self.left_pane.tab().uri.clone();
            self.navigate_pane(PaneId::Right, uri, false, cx);
        } else if !self.split_enabled {
            self.active_pane = PaneId::Left;
        }
        cx.notify();
    }

    fn on_focus_next_pane(&mut self, _: &FocusNextPane, _: &mut Window, cx: &mut Context<Self>) {
        if self.split_enabled {
            self.clear_path_edit();
            self.active_pane = self.active_pane.other();
            self.refresh_preview(cx);
            cx.notify();
        }
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        let mut cfg = ScribaConfig::load();
        cfg.sidebar_visible = self.sidebar_visible;
        let _ = cfg.save();
        cx.notify();
    }

    fn on_toggle_preview(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_visible = !self.preview_visible;
        let mut cfg = ScribaConfig::load();
        cfg.preview_visible = self.preview_visible;
        let _ = cfg.save();
        if self.preview_visible {
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    fn on_toggle_git_panel(&mut self, _: &ToggleGitPanel, _: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            return;
        }
        if self.git_snapshot.is_none() {
            self.show_toast("Not inside a Git repository", false, None, Duration::from_secs(2), cx);
            return;
        }
        self.git_panel_visible = !self.git_panel_visible;
        if self.git_panel_visible && self.git_panel.active_tab == GitPanelTab::History {
            self.git_load_history(cx);
        } else if !self.git_panel_visible {
            self.git_panel.editing_commit = false;
            self.git_panel.branch_picker_open = false;
            self.git_panel.branch_query.clear();
            self.git_panel.branch_selected = 0;
            self.git_panel.diff_loading = false;
            self.git_panel.diff_gen = self.git_panel.diff_gen.wrapping_add(1);
        }
        cx.notify();
    }

    fn on_open_fuzzy_finder(
        &mut self,
        _: &OpenFuzzyFinder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.menu_open = false;
        self.sort_menu_open = false;
        self.github_account_menu_open = false;
        self.context_menu = None;
        self.input_mode = InputMode::None;
        self.command_palette = None;
        self.fuzzy_finder = Some(FuzzyFinderState::default());
        self.update_fuzzy_results(cx);
        cx.notify();
    }

    fn on_open_command_palette(
        &mut self,
        _: &OpenCommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.menu_open = false;
        self.sort_menu_open = false;
        self.github_account_menu_open = false;
        self.context_menu = None;
        self.input_mode = InputMode::None;
        self.fuzzy_finder = None;
        self.command_palette = Some(CommandPaletteState::default());
        cx.notify();
    }

    fn on_focus_path_bar(&mut self, _: &FocusPathBar, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(fc) = &mut self.file_chooser {
            fc.editing_filename = false;
            fc.filter_menu_open = false;
        }
        let buf = self.active_pane_state().tab().uri.display_path();
        self.input_mode = InputMode::path_edit(buf);
        cx.notify();
    }

    fn on_new_window(&mut self, _: &NewWindow, _: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            return;
        }
        self.menu_open = false;
        self.sort_menu_open = false;
        let services = self.services.clone();
        let (uri, options) = {
            let tab = self.active_pane_state().tab();
            (
                tab.uri.clone(),
                WindowLaunchOptions {
                    initial_appearance: Some(self.portal_appearance),
                    initial_view_mode: Some(tab.view_mode),
                    initial_sort: Some(tab.model.sort),
                    initial_show_hidden: Some(tab.model.filter.show_hidden),
                    extra_tabs: Vec::new(),
                    initial_activation_token: None,
                    initial_highlight_uri: None,
                    initial_properties_uri: None,
                },
            )
        };
        cx.defer(move |cx| {
            open_workspace_window(services, uri, options, cx);
        });
        cx.notify();
    }

    fn on_new_tab(&mut self, _: &NewTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            return;
        }
        let pane_id = self.active_pane;
        let (uri, sort, show_hidden, view_mode) = {
            let tab = self.pane_state(pane_id).tab();
            (
                tab.uri.clone(),
                tab.model.sort,
                tab.model.filter.show_hidden,
                tab.view_mode,
            )
        };
        let pane = self.pane_state_mut(pane_id);
        let mut tab = TabState::new(uri.clone());
        tab.model.sort = sort;
        tab.model.filter.show_hidden = show_hidden;
        tab.view_mode = view_mode;
        pane.tabs.push(tab);
        pane.active_tab = pane.tabs.len() - 1;
        self.navigate_pane(pane_id, uri, false, cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_chooser.is_some() {
            self.cancel_file_chooser(window, cx);
            return;
        }
        let pane_id = self.active_pane;
        let pane = self.pane_state_mut(pane_id);
        if pane.tabs.len() <= 1 {
            window.remove_window();
            return;
        }
        pane.tabs.remove(pane.active_tab);
        pane.active_tab = pane.active_tab.min(pane.tabs.len() - 1);
        let uri = pane.tab().uri.clone();
        self.navigate_pane(pane_id, uri, false, cx);
    }

    fn on_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let (need_load_uri, need_graph) = {
            let pane = self.pane_state_mut(pane_id);
            if pane.tabs.len() <= 1 {
                return;
            }
            pane.active_tab = (pane.active_tab + 1) % pane.tabs.len();
            let tab = pane.tab();
            let need_load = (tab.model.entries.is_empty()
                && !tab.model.loading
                && tab.model.error.is_none())
            .then(|| tab.uri.clone());
            let need_graph =
                tab.view_mode == ViewMode::Graph && tab.graph.root_uri.as_ref() != Some(&tab.uri);
            (need_load, need_graph)
        };
        self.clear_path_edit();
        if let Some(uri) = need_load_uri {
            self.navigate_pane(pane_id, uri, false, cx);
        } else if need_graph {
            self.refresh_graph_for_pane(pane_id, cx);
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    fn on_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let (need_load_uri, need_graph) = {
            let pane = self.pane_state_mut(pane_id);
            if pane.tabs.len() <= 1 {
                return;
            }
            pane.active_tab = (pane.active_tab + pane.tabs.len() - 1) % pane.tabs.len();
            let tab = pane.tab();
            let need_load = (tab.model.entries.is_empty()
                && !tab.model.loading
                && tab.model.error.is_none())
            .then(|| tab.uri.clone());
            let need_graph =
                tab.view_mode == ViewMode::Graph && tab.graph.root_uri.as_ref() != Some(&tab.uri);
            (need_load, need_graph)
        };
        self.clear_path_edit();
        if let Some(uri) = need_load_uri {
            self.navigate_pane(pane_id, uri, false, cx);
        } else if need_graph {
            self.refresh_graph_for_pane(pane_id, cx);
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_path_edit();
        self.refresh_pane(self.active_pane, cx);
    }

    pub fn toggle_live_search(
        &mut self,
        toggle_off_if_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blocking_modal = self.auth_modal.is_some()
            || self.open_with_modal.is_some()
            || self.active_conflict.is_some()
            || self.properties_modal.is_some()
            || self.github_login_modal.is_some()
            || self.github_clone_modal.is_some()
            || self.gdrive_login_modal.is_some()
            || matches!(
                self.input_mode,
                InputMode::NewFolder(_) | InputMode::NewFile(_) | InputMode::Rename { .. }
            );
        if blocking_modal {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.menu_open = false;
        self.sort_menu_open = false;
        self.github_account_menu_open = false;
        self.context_menu = None;
        self.fuzzy_finder = None;
        self.command_palette = None;
        if let Some(fc) = &mut self.file_chooser {
            fc.editing_filename = false;
            fc.filter_menu_open = false;
        }

        if matches!(self.input_mode, InputMode::Filter { .. }) {
            if toggle_off_if_active {
                self.input_mode = InputMode::None;
                self.update_filter_query(self.active_pane, String::new(), cx);
            }
            return;
        }

        let pane_id = self.active_pane;
        let cur = self.pane_state(pane_id).tab().model.filter.query.clone();
        self.input_mode = InputMode::Filter { buffer: cur };
        cx.notify();
    }

    fn on_start_filter(&mut self, _: &StartFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_live_search(false, window, cx);
    }

    fn on_cancel_mode(&mut self, _: &CancelMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.properties_modal.take().is_some() {
            cx.notify();
            return;
        }
        if self.gdrive_login_modal.is_some() {
            self.close_gdrive_login_modal(cx);
            return;
        }
        if self.github_login_modal.is_some() {
            self.github_login_modal = None;
            cx.notify();
            return;
        }
        if self.github_clone_modal.as_ref().is_some_and(|m| !m.cloning) {
            self.github_clone_modal = None;
            cx.notify();
            return;
        }
        if self.github_account_menu_open {
            self.github_account_menu_open = false;
            cx.notify();
            return;
        }
        let git_panel_active = self.git_panel_visible && self.git_snapshot.is_some();
        if git_panel_active && self.git_panel.branch_picker_open {
            self.git_panel.branch_picker_open = false;
            self.git_panel.branch_query.clear();
            cx.notify();
            return;
        }
        if git_panel_active && self.git_panel.editing_commit {
            self.git_panel.editing_commit = false;
            cx.notify();
            return;
        }
        if self.marquee.take().is_some() {
            cx.notify();
            return;
        }
        if self.menu_open {
            self.menu_open = false;
            cx.notify();
        } else if self.sort_menu_open {
            self.sort_menu_open = false;
            cx.notify();
        } else if self.fuzzy_finder.is_some() {
            self.fuzzy_finder = None;
            cx.notify();
        } else if self.command_palette.is_some() {
            self.command_palette = None;
            cx.notify();
        } else if self.open_with_modal.is_some() {
            self.open_with_modal = None;
            cx.notify();
        } else if self.active_conflict.is_some() {
            self.answer_conflict(ConflictResolution::CancelAll, false, cx);
        } else if matches!(self.input_mode, InputMode::Filter { .. }) {
            self.input_mode = InputMode::None;
            self.update_filter_query(self.active_pane, String::new(), cx);
        } else if self.input_mode.is_active() {
            self.input_mode = InputMode::None;
            cx.notify();
        } else if self
            .file_chooser
            .as_ref()
            .is_some_and(|fc| fc.filter_menu_open)
        {
            if let Some(fc) = &mut self.file_chooser {
                fc.filter_menu_open = false;
            }
            cx.notify();
        } else if self
            .file_chooser
            .as_ref()
            .is_some_and(|fc| fc.confirm_overwrite.is_some())
        {
            if let Some(fc) = &mut self.file_chooser {
                fc.confirm_overwrite = None;
            }
            cx.notify();
        } else if self.file_chooser.is_some() {
            self.cancel_file_chooser(window, cx);
        } else if !self.active_pane_state().tab().model.filter.query.is_empty() {
            self.update_filter_query(self.active_pane, String::new(), cx);
        } else {
            let had_cut = !self.cut_uris.is_empty();
            if had_cut {
                self.cut_uris.clear();
            }
            let pane_id = self.active_pane;
            let is_graph = self.pane_state(pane_id).tab().view_mode == ViewMode::Graph;
            let had_selection = if is_graph {
                let g = &mut self.pane_state_mut(pane_id).tab_mut().graph;
                let had = g.selected.take().is_some();
                if had {
                    self.refresh_preview_for_entry(None, cx);
                }
                had
            } else {
                let had = self.pane_state(pane_id).tab().model.has_selection();
                if had {
                    self.pane_state_mut(pane_id)
                        .tab_mut()
                        .model
                        .clear_selection();
                    self.refresh_preview(cx);
                }
                had
            };
            if had_selection || had_cut {
                cx.notify();
            }
        }
    }

    fn on_sort_by_name(&mut self, _: &SortByName, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort_field(self.active_pane, SortField::Name, cx);
    }

    fn on_sort_by_size(&mut self, _: &SortBySize, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort_field(self.active_pane, SortField::Size, cx);
    }

    fn on_sort_by_modified(&mut self, _: &SortByModified, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort_field(self.active_pane, SortField::Modified, cx);
    }

    fn on_sort_by_kind(&mut self, _: &SortByKind, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort_field(self.active_pane, SortField::Kind, cx);
    }

    fn on_toggle_folders_first(
        &mut self,
        _: &ToggleFoldersFirst,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_directories_first(self.active_pane, cx);
    }

    fn on_new_folder(&mut self, _: &NewFolder, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(fc) = &mut self.file_chooser {
            fc.editing_filename = false;
            fc.filter_menu_open = false;
        }
        self.input_mode = InputMode::new_folder();
        cx.notify();
    }

    fn on_new_file(&mut self, _: &NewFile, _: &mut Window, cx: &mut Context<Self>) {
        self.input_mode = InputMode::new_file();
        cx.notify();
    }

    fn on_open_in_terminal(&mut self, _: &OpenInTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let dir_uri = self.active_pane_state().tab().uri.clone();
        self.open_in_terminal(dir_uri, cx);
    }

    fn on_compress_zip(&mut self, _: &CompressZip, _: &mut Window, cx: &mut Context<Self>) {
        self.compress_selected(ArchiveFormat::Zip, cx);
    }

    fn on_compress_tar_gz(&mut self, _: &CompressTarGz, _: &mut Window, cx: &mut Context<Self>) {
        self.compress_selected(ArchiveFormat::TarGz, cx);
    }

    fn on_open_properties(&mut self, _: &OpenProperties, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.active_selected_entries().into_iter().next() {
            self.open_properties_for_entry(entry, cx);
        } else {
            let uri = self.active_pane_state().tab().uri.clone();
            self.open_properties_for_uri(uri, cx);
        }
    }

    fn on_rename_selected(&mut self, _: &RenameSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.active_selected_entries().into_iter().next() {
            let is_dir = entry.is_dir_like();
            self.input_mode = InputMode::rename(entry.uri, entry.name, is_dir);
            cx.notify();
        }
    }

    fn on_copy_selected(&mut self, _: &CopySelected, _: &mut Window, cx: &mut Context<Self>) {
        self.write_clipboard(ClipboardAction::Copy, cx);
    }

    fn on_cut_selected(&mut self, _: &CutSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.write_clipboard(ClipboardAction::Cut, cx);
    }

    fn on_paste_here(&mut self, _: &PasteHere, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        self.paste_into_pane(pane_id, cx);
    }

    fn on_trash_selected(&mut self, _: &TrashSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.trash_selected_entries(cx);
    }

    fn on_delete_permanent(&mut self, _: &DeletePermanent, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_permanent_entries(cx);
    }

    fn on_extract_selected(&mut self, _: &ExtractSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.active_selected_entries().into_iter().next() else {
            return;
        };
        self.extract_archive_entry(&entry, cx);
    }

    fn on_pin_bookmark(&mut self, _: &PinBookmark, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_bookmark_current(cx);
    }

    fn on_set_view_list(&mut self, _: &SetViewList, _: &mut Window, cx: &mut Context<Self>) {
        self.pane_state_mut(self.active_pane).tab_mut().view_mode = ViewMode::List;
        let mut cfg = ScribaConfig::load();
        cfg.default_view = ViewMode::List.into();
        let _ = cfg.save();
        cx.notify();
    }

    fn on_set_view_grid(&mut self, _: &SetViewGrid, _: &mut Window, cx: &mut Context<Self>) {
        self.pane_state_mut(self.active_pane).tab_mut().view_mode = ViewMode::Grid;
        let mut cfg = ScribaConfig::load();
        cfg.default_view = ViewMode::Grid.into();
        let _ = cfg.save();
        cx.notify();
    }

    fn on_set_view_graph(&mut self, _: &SetViewGraph, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let need_scan = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            tab.view_mode = ViewMode::Graph;
            tab.graph.root_uri.as_ref() != Some(&tab.uri) || tab.graph.nodes.is_empty()
        };
        let mut cfg = ScribaConfig::load();
        cfg.default_view = ViewMode::Graph.into();
        let _ = cfg.save();
        if need_scan {
            self.refresh_graph_for_pane(pane_id, cx);
        }
        cx.notify();
    }

    pub fn refresh_graph_for_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let picker_dirs_only = self
            .file_chooser
            .as_ref()
            .is_some_and(|fc| fc.request.directory);
        let (uri, show_hidden, max_depth, include_files, fallback_entries, graph_gen) = {
            let pane = self.pane_state_mut(pane_id);
            let graph_gen = pane.next_graph_gen();
            let tab = pane.tab_mut();
            tab.graph.loading = true;
            tab.graph.drag = None;
            (
                tab.uri.clone(),
                tab.model.filter.show_hidden,
                tab.graph.max_depth,
                if picker_dirs_only {
                    false
                } else {
                    tab.graph.include_files
                },
                tab.model.entries.clone(),
                graph_gen,
            )
        };
        let vfs = self.services.vfs.clone();
        let bg = cx.background_executor().clone();
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let res = vfs
                .scan_graph(&uri, max_depth, 220, show_hidden, include_files)
                .await;
            let (snapshot, is_fallback) = match res {
                Ok(Some(snap)) => (snap, false),
                Ok(None) | Err(_) => (
                    build_fallback_snapshot(&uri, &fallback_entries, show_hidden, include_files),
                    true,
                ),
            };
            let truncated = snapshot.truncated;
            let (nodes, edges) = bg.spawn(async move { build_graph_layout(snapshot) }).await;
            let _ = this.update(cx, |view, cx| {
                let pane = view.pane_state_mut(pane_id);
                if pane.graph_gen != graph_gen {
                    return;
                }
                let tab = pane.tab_mut();
                tab.graph.root_uri = Some(uri);
                tab.graph.nodes = nodes;
                tab.graph.edges = edges;
                tab.graph.truncated = truncated;
                tab.graph.loading = false;
                tab.graph.hovered = None;
                tab.graph.selected = None;
                tab.graph.drag = None;
                tab.graph.fit_to_view();
                if is_fallback && tab.model.loading {
                    tab.graph.loading = true;
                }
                cx.notify();
            });
        });
        self.pane_state_mut(pane_id).graph_task = Some(task);
        cx.notify();
    }

    pub fn set_graph_depth(&mut self, pane_id: PaneId, depth: usize, cx: &mut Context<Self>) {
        let depth = depth.clamp(1, 3);
        let tab = self.pane_state_mut(pane_id).tab_mut();
        if tab.graph.max_depth != depth {
            tab.graph.max_depth = depth;
            self.refresh_graph_for_pane(pane_id, cx);
        }
    }

    pub fn toggle_graph_files(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if self
            .file_chooser
            .as_ref()
            .is_some_and(|fc| fc.request.directory)
        {
            return;
        }
        let tab = self.pane_state_mut(pane_id).tab_mut();
        tab.graph.include_files = !tab.graph.include_files;
        self.refresh_graph_for_pane(pane_id, cx);
    }

    pub fn zoom_graph(
        &mut self,
        pane_id: PaneId,
        factor: f32,
        cursor_window: Option<gpui::Point<gpui::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let tab = self.pane_state_mut(pane_id).tab_mut();
        let local_cursor = cursor_window.and_then(|pt| {
            let b = tab.graph.last_bounds.get()?;
            Some((
                f32::from(pt.x) - f32::from(b.origin.x),
                f32::from(pt.y) - f32::from(b.origin.y),
            ))
        });
        tab.graph.zoom_at(factor, local_cursor);
        cx.notify();
    }

    pub fn fit_graph_view(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        self.pane_state_mut(pane_id).tab_mut().graph.fit_to_view();
        cx.notify();
    }

    pub fn on_graph_mouse_down(
        &mut self,
        pane_id: PaneId,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let g = &mut tab.graph;
            let Some(b) = g.last_bounds.get() else {
                return;
            };
            let vw = f32::from(b.size.width);
            let vh = f32::from(b.size.height);
            let local_x = f32::from(ev.position.x) - f32::from(b.origin.x);
            let local_y = f32::from(ev.position.y) - f32::from(b.origin.y);
            let hit = g.hit_test(local_x, local_y, vw, vh);
            if ev.click_count >= 2
                && let Some(idx) = hit
                && let Some(node) = g.nodes.get(idx).cloned()
            {
                Some((node, tab.uri.clone()))
            } else {
                if let Some(idx) = hit
                    && let Some(node) = g.nodes.get(idx)
                {
                    g.drag = Some(GraphDragMode::Node {
                        idx,
                        start_screen: (local_x, local_y),
                        start_world: (node.x, node.y),
                        moved: false,
                    });
                } else {
                    g.drag = Some(GraphDragMode::Pan {
                        start_screen: (local_x, local_y),
                        start_pan: (g.pan_x, g.pan_y),
                        moved: false,
                    });
                }
                None
            }
        };

        if let Some((node, cur_uri)) = action {
            if node.depth == 0 {
                if let Some(parent) = cur_uri.parent() {
                    self.navigate_pane(pane_id, parent, true, cx);
                }
            } else if node.entry.is_dir_like() {
                self.navigate_pane(pane_id, node.entry.uri, true, cx);
            } else if self.file_chooser.is_some() {
                self.on_file_chooser_entry_activate(node.entry.uri, cx);
                self.confirm_file_chooser(window, cx);
            } else {
                self.open_entry(pane_id, node.entry, cx);
            }
        }
    }

    pub fn on_graph_mouse_move(
        &mut self,
        pane_id: PaneId,
        ev: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let g = &mut self.pane_state_mut(pane_id).tab_mut().graph;
        if g.drag.is_some() {
            return;
        }
        let Some(b) = g.last_bounds.get() else {
            return;
        };
        let vw = f32::from(b.size.width);
        let vh = f32::from(b.size.height);
        let local_x = f32::from(ev.position.x) - f32::from(b.origin.x);
        let local_y = f32::from(ev.position.y) - f32::from(b.origin.y);
        let hit = g.hit_test(local_x, local_y, vw, vh);
        if hit != g.hovered {
            g.hovered = hit;
            cx.notify();
        }
    }

    pub fn update_graph_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let g = &mut self.pane_state_mut(pane_id).tab_mut().graph;
        if g.drag.is_none() {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish_graph_drag(cx);
            return;
        }
        let Some(b) = g.last_bounds.get() else {
            return;
        };
        let local_x = f32::from(ev.position.x) - f32::from(b.origin.x);
        let local_y = f32::from(ev.position.y) - f32::from(b.origin.y);
        let zoom = g.zoom.max(0.01);

        if let Some(drag) = &mut g.drag {
            match drag {
                GraphDragMode::Pan {
                    start_screen,
                    start_pan,
                    moved,
                } => {
                    let dx = local_x - start_screen.0;
                    let dy = local_y - start_screen.1;
                    if dx * dx + dy * dy >= 16.0 {
                        *moved = true;
                    }
                    if *moved {
                        g.pan_x = start_pan.0 - dx / zoom;
                        g.pan_y = start_pan.1 - dy / zoom;
                        cx.notify();
                    }
                }
                GraphDragMode::Node {
                    idx,
                    start_screen,
                    start_world,
                    moved,
                } => {
                    let dx = local_x - start_screen.0;
                    let dy = local_y - start_screen.1;
                    if dx * dx + dy * dy >= 16.0 {
                        *moved = true;
                    }
                    let node_idx = *idx;
                    let nx = start_world.0 + dx / zoom;
                    let ny = start_world.1 + dy / zoom;
                    if *moved
                        && let Some(node) = g.nodes.get_mut(node_idx)
                    {
                        node.x = nx;
                        node.y = ny;
                        node.pinned = true;
                        g.hovered = Some(node_idx);
                        cx.notify();
                    }
                }
            }
        }
    }

    pub fn finish_graph_drag(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let click_result = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let Some(drag) = tab.graph.drag.take() else {
                return;
            };
            match drag {
                GraphDragMode::Node { idx, moved: false, .. } => {
                    tab.graph.selected = Some(idx);
                    if let Some(node) = tab.graph.nodes.get(idx).cloned() {
                        if node.depth == 1 {
                            tab.model.select_uris(
                                std::slice::from_ref(&node.entry.uri),
                                Some(&node.entry.uri),
                            );
                        } else {
                            tab.model.clear_selection();
                        }
                        Some(Some(node.entry))
                    } else {
                        Some(None)
                    }
                }
                GraphDragMode::Pan { moved: false, .. } => {
                    tab.graph.selected = None;
                    tab.model.clear_selection();
                    Some(None)
                }
                _ => None,
            }
        };
        if let Some(entry_opt) = click_result {
            if let Some(ref entry) = entry_opt
                && !entry.is_dir_like()
                && self.file_chooser.is_some()
            {
                self.on_file_chooser_entry_activate(entry.uri.clone(), cx);
            }
            self.refresh_preview_for_entry(entry_opt, cx);
            cx.notify();
        }
    }

    fn on_grid_zoom_in(&mut self, _: &GridZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.zoom_graph(pane_id, 1.2, None, cx);
        } else {
            self.adjust_grid_zoom(1, cx);
        }
    }

    fn on_grid_zoom_out(&mut self, _: &GridZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.zoom_graph(pane_id, 1.0 / 1.2, None, cx);
        } else {
            self.adjust_grid_zoom(-1, cx);
        }
    }

    fn on_grid_zoom_reset(&mut self, _: &GridZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        if self.pane_state(pane_id).tab().view_mode == ViewMode::Graph {
            self.fit_graph_view(pane_id, cx);
        } else {
            self.reset_grid_zoom(cx);
        }
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    fn render_header_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let mono = self.services.mono_font.clone();
        let pane_id = self.active_pane;
        let tab = self.pane_state(pane_id).tab();
        let can_back = !tab.back_stack.is_empty();
        let can_fwd = !tab.forward_stack.is_empty();
        let view_mode = tab.view_mode;
        let active_uri = tab.uri.clone();
        let is_bookmarked = self.bookmarks.iter().any(|b| b.uri == active_uri);
        let is_maximized = window.is_maximized();
        let editing_path = matches!(self.input_mode, InputMode::PathEdit { .. });
        let filtering = matches!(self.input_mode, InputMode::Filter { .. });
        let match_count = tab.model.visible_indices.len();
        let picker_title = self.file_chooser.as_ref().map(|fc| fc.request.title.clone());
        let is_picker = picker_title.is_some();

        let path_pill_content: AnyElement = if let InputMode::PathEdit(edit) = &self.input_mode {
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(mono)
                .flex()
                .items_center()
                .overflow_hidden()
                .child(render_text_edit_line(edit, 56, 14.0, t))
                .into_any_element()
        } else if let InputMode::Filter { buffer } = &self.input_mode {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1p5()
                .child(render_mono_svg(ICON_SEARCH_SVG, 13.0, t.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(if buffer.is_empty() {
                            t.text_muted
                        } else {
                            t.text_primary
                        })
                        .child(if buffer.is_empty() {
                            "▏Search files and folders…".to_string()
                        } else {
                            format!("{buffer}▏")
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_family(mono)
                        .text_color(t.text_muted)
                        .child(if tab.model.searching {
                            format!("{match_count}+")
                        } else {
                            format!("{match_count}")
                        }),
                )
                .child(
                    div()
                        .id("hdr-filter-clear")
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                this.input_mode = InputMode::None;
                                let p = this.active_pane;
                                this.update_filter_query(p, String::new(), cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(render_mono_svg(ICON_CLOSE_SM_SVG, 11.0, t.text_muted)),
                )
                .into_any_element()
        } else {
            let crumbs = active_uri.breadcrumbs();
            let last_ix = crumbs.len().saturating_sub(1);
            let mut crumbs_row = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_0p5()
                .overflow_hidden();
            for (ix, (label, target_uri)) in crumbs.into_iter().enumerate() {
                let is_last = ix == last_ix;
                if ix > 1 {
                    crumbs_row =
                        crumbs_row.child(div().text_xs().text_color(t.text_muted).child("/"));
                }
                crumbs_row = crumbs_row.child(
                    div()
                        .id(SharedString::from(format!("hdr-crumb-{ix}")))
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_xs()
                        .flex_shrink_0()
                        .when(is_last, |el| {
                            el.font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.text_primary)
                        })
                        .when(!is_last, |el| {
                            el.text_color(t.text_secondary)
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                let p = this.active_pane;
                                this.navigate_pane(p, target_uri.clone(), true, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(label),
                );
            }
            crumbs_row.into_any_element()
        };

        let left_sidebar_header = self.sidebar_visible.then(|| {
            div()
                .w(px(SIDEBAR_WIDTH_PX))
                .flex_shrink_0()
                .h_full()
                .px_2()
                .bg(t.bg_panel)
                .border_r_1()
                .border_color(t.border)
                .flex()
                .items_center()
                .gap_1()
                .child(header_icon_btn(
                    "hdr-search",
                    ICON_SEARCH_SVG,
                    15.0,
                    filtering,
                    true,
                    t,
                    cx.listener(|this, _ev, w, cx| {
                        this.toggle_live_search(true, w, cx);
                    }),
                ))
                .child(if let Some(title) = picker_title {
                    div()
                        .id("hdr-picker-title")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .window_control_area(WindowControlArea::Drag)
                        .tooltip(simple_tooltip(title.clone(), t))
                        .child(div().min_w_0().truncate().child(title))
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .window_control_area(WindowControlArea::Drag)
                        .child(render_scriba_logo(17.0, t.is_dark))
                        .child("Scriba")
                        .into_any_element()
                })
                .child(header_icon_btn(
                    "hdr-menu",
                    ICON_MENU_SVG,
                    15.0,
                    self.menu_open,
                    true,
                    t,
                    cx.listener(|this, _ev, _w, cx| {
                        this.sort_menu_open = false;
                        this.github_account_menu_open = false;
                        if let Some(fc) = &mut this.file_chooser {
                            fc.filter_menu_open = false;
                        }
                        this.menu_open = !this.menu_open;
                        cx.notify();
                    }),
                ))
        });

        let drag_spacer = |id: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_w(px(8.0))
                .h_full()
                .window_control_area(WindowControlArea::Drag)
        };

        let main_header = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .px_3()
            .bg(t.bg_toolbar)
            .border_b_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(!self.sidebar_visible, |el| {
                        el.child(header_icon_btn(
                            "hdr-sidebar-restore",
                            ICON_SIDEBAR_SVG,
                            15.0,
                            false,
                            true,
                            t,
                            cx.listener(|this, _ev, _w, cx| {
                                this.sidebar_visible = true;
                                let mut cfg = ScribaConfig::load();
                                cfg.sidebar_visible = true;
                                let _ = cfg.save();
                                cx.notify();
                            }),
                        ))
                        .child(header_icon_btn(
                            "hdr-menu-collapsed",
                            ICON_MENU_SVG,
                            15.0,
                            self.menu_open,
                            true,
                            t,
                            cx.listener(|this, _ev, _w, cx| {
                                this.sort_menu_open = false;
                                this.github_account_menu_open = false;
                                if let Some(fc) = &mut this.file_chooser {
                                    fc.filter_menu_open = false;
                                }
                                this.menu_open = !this.menu_open;
                                cx.notify();
                            }),
                        ))
                        .child(header_icon_btn(
                            "hdr-search-collapsed",
                            ICON_SEARCH_SVG,
                            15.0,
                            filtering,
                            true,
                            t,
                            cx.listener(|this, _ev, w, cx| {
                                this.toggle_live_search(true, w, cx);
                            }),
                        ))
                    })
                    .child(header_icon_btn(
                        "btn-back",
                        ICON_CHEVRON_LEFT_SVG,
                        14.0,
                        false,
                        can_back,
                        t,
                        cx.listener(|this, _ev, w, cx| this.on_go_back(&GoBack, w, cx)),
                    ))
                    .child(header_icon_btn(
                        "btn-fwd",
                        ICON_CHEVRON_RIGHT_SVG,
                        14.0,
                        false,
                        can_fwd,
                        t,
                        cx.listener(|this, _ev, w, cx| this.on_go_forward(&GoForward, w, cx)),
                    )),
            )
            .child(drag_spacer("hdr-drag-l"))
            .child(
                div()
                    .id("hdr-path-pill")
                    .w(px(540.0))
                    .min_w(px(180.0))
                    .max_w(px(620.0))
                    .flex_shrink(1.0)
                    .h(px(30.0))
                    .px_2p5()
                    .rounded(px(7.0))
                    .bg(t.bg_input)
                    .border_1()
                    .border_color(if editing_path || filtering {
                        t.border_focused
                    } else {
                        t.border
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .overflow_hidden()
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _ev, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.menu_open = false;
                        if let Some(fc) = &mut this.file_chooser {
                            fc.editing_filename = false;
                            fc.filter_menu_open = false;
                        }
                        if !matches!(
                            this.input_mode,
                            InputMode::PathEdit { .. } | InputMode::Filter { .. }
                        ) {
                            let buf = this.active_pane_state().tab().uri.display_path();
                            this.input_mode = InputMode::path_edit(buf);
                            cx.notify();
                        }
                    }))
                    .child(path_pill_content)
                    .when(!is_picker && !editing_path && !filtering, |el| {
                        el.child(
                            div()
                                .id("hdr-star")
                                .w(px(22.0))
                                .h(px(22.0))
                                .flex_shrink_0()
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _w, cx| {
                                        this.toggle_bookmark_current(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(render_mono_svg(
                                    if is_bookmarked {
                                        ICON_STAR_FILLED_SVG
                                    } else {
                                        ICON_STAR_SVG
                                    },
                                    13.0,
                                    if is_bookmarked {
                                        t.warning
                                    } else {
                                        t.text_muted
                                    },
                                )),
                        )
                    }),
            )
            .child(drag_spacer("hdr-drag-r"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when(is_picker, |el| {
                        el.child(
                            div()
                                .id("fc-btn-new-folder")
                                .w(px(28.0))
                                .h(px(28.0))
                                .flex_shrink_0()
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .tooltip(simple_tooltip("New Folder (Ctrl+Shift+N)", t))
                                .hover(|s| s.bg(t.bg_hover))
                                .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _ev, w, cx| {
                                    this.on_new_folder(&NewFolder, w, cx);
                                }))
                                .child(render_mono_svg(
                                    ICON_FOLDER_PLUS_SVG,
                                    15.0,
                                    t.text_secondary,
                                )),
                        )
                    })
                    .when(!is_picker, |el| {
                        el.when_some(self.git_snapshot.as_ref(), |el, snap| {
                            let dirty = snap.total_dirty();
                            let label = if dirty > 0 {
                                format!("{} · {dirty}", snap.branch)
                            } else {
                                snap.branch.clone()
                            };
                            let active = self.git_panel_visible;
                            el.child(
                                div()
                                    .id("hdr-git-pill")
                                    .h(px(28.0))
                                    .px_2()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(if active { t.accent } else { t.border })
                                    .bg(if active { t.bg_selected } else { t.bg_input })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(if active {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .tooltip(simple_tooltip("Toggle Git Inspector (Ctrl+G)", t))
                                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|this, _ev, w, cx| {
                                        this.on_toggle_git_panel(&ToggleGitPanel, w, cx);
                                    }))
                                    .child(render_mono_svg(
                                        ICON_GIT_BRANCH_SVG,
                                        12.0,
                                        if active { t.accent } else { t.text_secondary },
                                    ))
                                    .child(div().max_w(px(120.0)).truncate().child(label)),
                            )
                        })
                    })
                    .child(
                        div()
                            .p(px(2.0))
                            .rounded(px(6.0))
                            .bg(t.bg_input)
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .id("btn-view-grid")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(simple_tooltip("Grid View (Ctrl+1)", t))
                                    .when(view_mode == ViewMode::Grid, |el| {
                                        el.bg(t.bg_selected)
                                    })
                                    .when(view_mode != ViewMode::Grid, |el| {
                                        el.hover(|s| s.bg(t.bg_hover))
                                    })
                                    .on_click(cx.listener(|this, _ev, w, cx| {
                                        this.on_set_view_grid(&SetViewGrid, w, cx);
                                    }))
                                    .child(render_mono_svg(
                                        ICON_GRID_SVG,
                                        13.0,
                                        if view_mode == ViewMode::Grid {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-view-list")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(simple_tooltip("List View (Ctrl+2)", t))
                                    .when(view_mode == ViewMode::List, |el| {
                                        el.bg(t.bg_selected)
                                    })
                                    .when(view_mode != ViewMode::List, |el| {
                                        el.hover(|s| s.bg(t.bg_hover))
                                    })
                                    .on_click(cx.listener(|this, _ev, w, cx| {
                                        this.on_set_view_list(&SetViewList, w, cx);
                                    }))
                                    .child(render_mono_svg(
                                        ICON_LIST_SVG,
                                        13.0,
                                        if view_mode == ViewMode::List {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-view-graph")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(simple_tooltip("Graph View (Ctrl+3)", t))
                                    .when(view_mode == ViewMode::Graph, |el| {
                                        el.bg(t.bg_selected)
                                    })
                                    .when(view_mode != ViewMode::Graph, |el| {
                                        el.hover(|s| s.bg(t.bg_hover))
                                    })
                                    .on_click(cx.listener(|this, _ev, w, cx| {
                                        this.on_set_view_graph(&SetViewGraph, w, cx);
                                    }))
                                    .child(render_mono_svg(
                                        ICON_GRAPH_SVG,
                                        13.0,
                                        if view_mode == ViewMode::Graph {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    )),
                            )
                            .child(div().w(px(1.0)).h(px(14.0)).mx(px(1.0)).bg(t.border))
                            .child({
                                let sort_open = self.sort_menu_open;
                                let tip = format!(
                                    "Sort & View Options — {}",
                                    sort_spec_label(tab.model.sort)
                                );
                                div()
                                    .id("btn-sort-menu")
                                    .w(px(22.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(simple_tooltip(tip, t))
                                    .when(sort_open, |el| el.bg(t.bg_selected))
                                    .when(!sort_open, |el| el.hover(|s| s.bg(t.bg_hover)))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.menu_open = false;
                                        this.github_account_menu_open = false;
                                        this.context_menu = None;
                                        if let Some(fc) = &mut this.file_chooser {
                                            fc.filter_menu_open = false;
                                        }
                                        this.sort_menu_open = !this.sort_menu_open;
                                        cx.notify();
                                    }))
                                    .child(render_mono_svg(
                                        ICON_CHEVRON_DOWN_SVG,
                                        12.0,
                                        if sort_open {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    ))
                            }),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).mx_0p5().bg(t.border))
                    .when(is_picker, |el| {
                        el.child(
                            div()
                                .id("fc-btn-cancel-top")
                                .h(px(28.0))
                                .px_2p5()
                                .flex_shrink_0()
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_secondary)
                                .border_1()
                                .border_color(t.border)
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _ev, window, cx| {
                                    this.cancel_file_chooser(window, cx);
                                }))
                                .child(render_mono_svg(ICON_CLOSE_SM_SVG, 11.0, t.text_secondary))
                                .child("Cancel"),
                        )
                    })
                    .when(!is_picker, |el| {
                        let signed_in_user = self.github_status.username().map(ToOwned::to_owned);
                        let avatar_path = self.github_avatar_path.clone();
                        let menu_open = self.github_account_menu_open;
                        let tip = match &signed_in_user {
                            Some(u) => format!("@{u} — GitHub account"),
                            None => "Sign in to GitHub".into(),
                        };
                        let avatar_inner: AnyElement = match (&signed_in_user, avatar_path) {
                            (Some(_), Some(path)) => div()
                                .w(px(20.0))
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .overflow_hidden()
                                .border_1()
                                .border_color(if menu_open { t.accent } else { t.border })
                                .child(
                                    img(path)
                                        .size_full()
                                        .rounded_full()
                                        .object_fit(ObjectFit::Cover),
                                )
                                .into_any_element(),
                            (Some(u), None) => {
                                let initial = u
                                    .chars()
                                    .next()
                                    .map(|c| c.to_uppercase().collect::<String>())
                                    .unwrap_or_else(|| "G".into());
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded_full()
                                    .bg(t.accent)
                                    .text_size(px(10.5))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(t.on_accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(initial)
                                    .into_any_element()
                            }
                            (None, _) => {
                                render_mono_svg(ICON_GITHUB_SVG, 15.0, t.text_secondary)
                            }
                        };
                        el.child(
                            div()
                                .id("hdr-github-avatar")
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .tooltip(simple_tooltip(tip, t))
                                .when(menu_open, |el| el.bg(t.bg_selected))
                                .when(!menu_open, |el| el.hover(|s| s.bg(t.bg_hover)))
                                .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _ev, _w, cx| {
                                    if this.github_status.is_signed_in() {
                                        this.menu_open = false;
                                        this.sort_menu_open = false;
                                        this.github_account_menu_open =
                                            !this.github_account_menu_open;
                                        cx.notify();
                                    } else {
                                        this.open_github_login_modal(cx);
                                    }
                                }))
                                .child(avatar_inner),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_0p5()
                                .flex_shrink_0()
                                .child(win_ctrl_btn(
                                    "win-min",
                                    ICON_WIN_MIN_SVG,
                                    WindowControlArea::Min,
                                    false,
                                    t,
                                    |_ev, window, _cx| window.minimize_window(),
                                ))
                                .child(win_ctrl_btn(
                                    "win-max",
                                    if is_maximized {
                                        ICON_WIN_RESTORE_SVG
                                    } else {
                                        ICON_WIN_MAX_SVG
                                    },
                                    WindowControlArea::Max,
                                    false,
                                    t,
                                    |_ev, window, _cx| window.zoom_window(),
                                ))
                                .child(win_ctrl_btn(
                                    "win-close",
                                    ICON_WIN_CLOSE_SVG,
                                    WindowControlArea::Close,
                                    true,
                                    t,
                                    |_ev, window, _cx| window.remove_window(),
                                )),
                        )
                    }),
            );

        div()
            .id("scriba-header-bar")
            .h(px(HEADER_BAR_HEIGHT_PX))
            .flex_shrink_0()
            .w_full()
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |ev, window, _cx| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .on_mouse_down(MouseButton::Right, |ev, window, cx| {
                window.show_window_menu(ev.position);
                cx.stop_propagation();
            })
            .when_some(left_sidebar_header, |el, left| el.child(left))
            .child(main_header)
            .into_any_element()
    }

    fn render_tab_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pane_id = self.active_pane;
        let pane = self.pane_state(pane_id);
        if pane.tabs.len() <= 1 {
            return None;
        }
        let t = self.theme;
        let active_tab_ix = pane.active_tab;
        let tabs: Vec<(usize, String)> = pane
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| (i, tab.title()))
            .collect();

        let mut strip = div()
            .h(px(TAB_BAR_HEIGHT_PX))
            .flex_shrink_0()
            .w_full()
            .px_2()
            .bg(t.bg_panel)
            .border_b_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden();

        for (ix, title) in tabs {
            let is_cur = ix == active_tab_ix;
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("tab-{ix}")))
                    .flex_1()
                    .min_w(px(64.0))
                    .h(px(22.0))
                    .px_2()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .when(is_cur, |el| {
                        el.bg(t.bg_selected).text_color(t.text_primary)
                    })
                    .when(!is_cur, |el| {
                        el.text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    })
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.clear_path_edit();
                        let (need_load_uri, need_graph) = {
                            let pane = this.pane_state_mut(pane_id);
                            pane.active_tab = ix;
                            let tab = pane.tab();
                            let need_load = (tab.model.entries.is_empty()
                                && !tab.model.loading
                                && tab.model.error.is_none())
                            .then(|| tab.uri.clone());
                            let need_graph = tab.view_mode == ViewMode::Graph
                                && tab.graph.root_uri.as_ref() != Some(&tab.uri);
                            (need_load, need_graph)
                        };
                        if let Some(uri) = need_load_uri {
                            this.navigate_pane(pane_id, uri, false, cx);
                        } else if need_graph {
                            this.refresh_graph_for_pane(pane_id, cx);
                        }
                        this.refresh_preview(cx);
                        cx.notify();
                    }))
                    .child(div().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{ix}")))
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_shrink_0()
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(t.bg_badge))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, _window, cx| {
                                    this.clear_path_edit();
                                    let p = this.pane_state_mut(pane_id);
                                    if p.tabs.len() > 1 {
                                        p.tabs.remove(ix);
                                        p.active_tab = p.active_tab.min(p.tabs.len() - 1);
                                        let uri = p.tab().uri.clone();
                                        this.navigate_pane(pane_id, uri, false, cx);
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(render_mono_svg(ICON_CLOSE_SM_SVG, 11.0, t.text_muted)),
                    ),
            );
        }

        strip = strip.child(
            div()
                .id("btn-new-tab")
                .w(px(22.0))
                .h(px(22.0))
                .flex_shrink_0()
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(t.bg_hover))
                .on_click(cx.listener(|this, _ev, w, cx| this.on_new_tab(&NewTab, w, cx)))
                .child(render_mono_svg(ICON_PLUS_SVG, 13.0, t.text_secondary)),
        );

        Some(strip.into_any_element())
    }

    fn render_app_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.menu_open {
            return None;
        }
        let t = self.theme;
        let mono = self.services.mono_font.clone();
        let show_hidden = self.active_pane_state().tab().model.filter.show_hidden;
        let zoom_pct = self.grid_zoom().percent;
        let active_theme_mode = self.theme_mode;
        let is_picker = self.file_chooser.is_some();

        let divider = || div().my_1().mx_1().h(px(1.0)).bg(t.border);

        let menu_panel = div()
            .id("app-menu-panel")
            .mt(px(HEADER_BAR_HEIGHT_PX + 2.0))
            .ml(px(12.0))
            .w(px(268.0))
            .p_1p5()
            .rounded(px(8.0))
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(div().text_color(t.text_secondary).child("Icon Size"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("menu-zoom-out")
                                    .w(px(24.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.adjust_grid_zoom(-1, cx);
                                    }))
                                    .child("−"),
                            )
                            .child(
                                div()
                                    .id("menu-zoom-reset")
                                    .w(px(42.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .font_family(mono.clone())
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.reset_grid_zoom(cx);
                                    }))
                                    .child(format!("{zoom_pct}%")),
                            )
                            .child(
                                div()
                                    .id("menu-zoom-in")
                                    .w(px(24.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.adjust_grid_zoom(1, cx);
                                    }))
                                    .child("+"),
                            ),
                    ),
            )
            .child(divider())
            .when(!is_picker, |el| {
                el.child(menu_row(
                    "menu-new-window",
                    "New Window",
                    "Ctrl+N",
                    false,
                    mono.clone(),
                    t,
                    cx.listener(|this, _ev, w, cx| {
                        this.menu_open = false;
                        this.on_new_window(&NewWindow, w, cx);
                    }),
                ))
                .child(menu_row(
                    "menu-new-tab",
                    "New Tab",
                    "Ctrl+T",
                    false,
                    mono.clone(),
                    t,
                    cx.listener(|this, _ev, w, cx| {
                        this.menu_open = false;
                        this.on_new_tab(&NewTab, w, cx);
                    }),
                ))
            })
            .child(menu_row(
                "menu-new-folder",
                "New Folder",
                "Ctrl+Shift+N",
                false,
                mono.clone(),
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_new_folder(&NewFolder, w, cx);
                }),
            ))
            .child(divider())
            .when(!is_picker, |el| {
                el.child(menu_row(
                    "menu-split",
                    "Dual-Pane Split",
                    "Ctrl+\\",
                    self.split_enabled,
                    mono.clone(),
                    t,
                    cx.listener(|this, _ev, w, cx| {
                        this.menu_open = false;
                        this.on_toggle_split(&ToggleSplitPane, w, cx);
                    }),
                ))
            })
            .child(menu_row(
                "menu-preview",
                "Quick Preview",
                "F4",
                self.preview_visible,
                mono.clone(),
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_toggle_preview(&TogglePreview, w, cx);
                }),
            ))
            .when(!is_picker && self.git_snapshot.is_some(), |el| {
                el.child(menu_row(
                    "menu-git-panel",
                    "Git Panel",
                    "Ctrl+G",
                    self.git_panel_visible,
                    mono.clone(),
                    t,
                    cx.listener(|this, _ev, w, cx| {
                        this.menu_open = false;
                        this.on_toggle_git_panel(&ToggleGitPanel, w, cx);
                    }),
                ))
            })
            .child(menu_row(
                "menu-hidden",
                "Show Hidden Files",
                "Ctrl+H",
                show_hidden,
                mono.clone(),
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_toggle_hidden(&ToggleHidden, w, cx);
                }),
            ))
            .child(menu_row(
                "menu-sidebar",
                "Sidebar",
                "Ctrl+B",
                self.sidebar_visible,
                mono.clone(),
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_toggle_sidebar(&ToggleSidebar, w, cx);
                }),
            ))
            .child(divider())
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("Theme"),
            )
            .children(
                [
                    ("menu-theme-auto", "Auto (System)", ThemeMode::Auto, Theme::for_mode(if t.is_dark { ThemeMode::CarbonDark } else { ThemeMode::PureLight })),
                    ("menu-theme-carbon", "Carbon Dark", ThemeMode::CarbonDark, Theme::carbon_dark()),
                    ("menu-theme-slate", "Slate Dark", ThemeMode::SlateDark, Theme::slate_dark()),
                    ("menu-theme-pure-light", "Pure Light", ThemeMode::PureLight, Theme::pure_light()),
                    ("menu-theme-paper", "Paper Light", ThemeMode::PaperLight, Theme::paper_light()),
                ]
                .into_iter()
                .map(|(id, label, mode, swatch)| {
                    let is_active = active_theme_mode == mode;
                    theme_menu_row(
                        id,
                        label,
                        swatch,
                        is_active,
                        t,
                        cx.listener(move |this, _ev, _w, cx| {
                            this.set_theme(mode, cx);
                        }),
                    )
                }),
            )
            .child(divider())
            .child(menu_row(
                "menu-reload",
                "Reload",
                "F5",
                false,
                mono.clone(),
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_refresh(&Refresh, w, cx);
                }),
            ))
            .child(menu_row(
                "menu-palette",
                "Command Palette…",
                "Ctrl+Shift+P",
                false,
                mono,
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.menu_open = false;
                    this.on_open_command_palette(&OpenCommandPalette, w, cx);
                }),
            ));

        Some(
            div()
                .id("app-menu-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_start()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _w, cx| {
                        this.menu_open = false;
                        cx.notify();
                    }),
                )
                .child(menu_panel)
                .into_any_element(),
        )
    }

    fn render_sort_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.sort_menu_open {
            return None;
        }
        let t = self.theme;
        let mono = self.services.mono_font.clone();
        let pane_id = self.active_pane;
        let model = &self.pane_state(pane_id).tab().model;
        let sort = model.sort;
        let show_hidden = model.filter.show_hidden;

        let divider = || div().my_1().mx_1().h(px(1.0)).bg(t.border);
        let size_hint = if sort.field == SortField::Size {
            if sort.direction == SortDirection::Descending {
                "↓"
            } else {
                "↑"
            }
        } else {
            ""
        };
        let type_hint = if sort.field == SortField::Kind {
            if sort.direction == SortDirection::Ascending {
                "↑"
            } else {
                "↓"
            }
        } else {
            ""
        };

        let zoom_pct = self.grid_zoom().percent;
        let sort_menu_mr = if self.file_chooser.is_some() {
            104.0
        } else {
            140.0
        };
        let card = div()
            .id("sort-menu-popover")
            .mt(px(HEADER_BAR_HEIGHT_PX + 2.0))
            .mr(px(sort_menu_mr))
            .w(px(228.0))
            .p_1p5()
            .rounded(px(8.0))
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .h(px(28.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(div().text_color(t.text_secondary).child("Icon Size"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("sort-zoom-out")
                                    .w(px(24.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.adjust_grid_zoom(-1, cx);
                                    }))
                                    .child("−"),
                            )
                            .child(
                                div()
                                    .id("sort-zoom-reset")
                                    .w(px(42.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .font_family(mono.clone())
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.reset_grid_zoom(cx);
                                    }))
                                    .child(format!("{zoom_pct}%")),
                            )
                            .child(
                                div()
                                    .id("sort-zoom-in")
                                    .w(px(24.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(t.text_primary)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.adjust_grid_zoom(1, cx);
                                    }))
                                    .child("+"),
                            ),
                    ),
            )
            .child(divider())
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("Sort"),
            )
            .child(menu_row(
                "sort-opt-az",
                "A–Z",
                "",
                sort.field == SortField::Name && sort.direction == SortDirection::Ascending,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_spec(pane_id, SortField::Name, SortDirection::Ascending, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-za",
                "Z–A",
                "",
                sort.field == SortField::Name && sort.direction == SortDirection::Descending,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_spec(pane_id, SortField::Name, SortDirection::Descending, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-last-mod",
                "Last Modified",
                "",
                sort.field == SortField::Modified && sort.direction == SortDirection::Descending,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_spec(pane_id, SortField::Modified, SortDirection::Descending, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-first-mod",
                "First Modified",
                "",
                sort.field == SortField::Modified && sort.direction == SortDirection::Ascending,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_spec(pane_id, SortField::Modified, SortDirection::Ascending, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-size",
                "Size",
                size_hint,
                sort.field == SortField::Size,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_field(pane_id, SortField::Size, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-type",
                "Type",
                type_hint,
                sort.field == SortField::Kind,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.sort_menu_open = false;
                    this.set_sort_field(pane_id, SortField::Kind, cx);
                }),
            ))
            .child(divider())
            .child(menu_row(
                "sort-opt-folders-first",
                "Folders Before Files",
                "",
                sort.directories_first,
                mono.clone(),
                t,
                cx.listener(move |this, _ev, _w, cx| {
                    this.toggle_directories_first(pane_id, cx);
                }),
            ))
            .child(menu_row(
                "sort-opt-hidden",
                "Show Hidden Files",
                "Ctrl+H",
                show_hidden,
                mono.clone(),
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.toggle_hidden_active(cx);
                }),
            ))
            .child(divider())
            .child(menu_row(
                "sort-opt-reload",
                "Reload",
                "F5",
                false,
                mono,
                t,
                cx.listener(|this, _ev, w, cx| {
                    this.sort_menu_open = false;
                    this.on_refresh(&Refresh, w, cx);
                }),
            ));

        Some(
            div()
                .id("sort-menu-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_end()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _w, cx| {
                        this.sort_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn render_github_account_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.github_account_menu_open {
            return None;
        }
        let CloudAccountStatus::SignedIn {
            username,
            display_name,
            ..
        } = &self.github_status
        else {
            return None;
        };
        let t = self.theme;
        let user_handle = format!("@{username}");
        let profile_url = format!("https://github.com/{username}");
        let primary_name = display_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(username.as_str())
            .to_string();
        let initial = username
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_else(|| "G".into());

        let avatar_el: AnyElement = if let Some(path) = self.github_avatar_path.clone() {
            div()
                .w(px(28.0))
                .h(px(28.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .overflow_hidden()
                .border_1()
                .border_color(t.border)
                .child(
                    img(path)
                        .size_full()
                        .rounded_full()
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element()
        } else {
            div()
                .w(px(28.0))
                .h(px(28.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(t.accent)
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(t.on_accent)
                .flex()
                .items_center()
                .justify_center()
                .child(initial)
                .into_any_element()
        };

        let card = div()
            .id("gh-account-popover")
            .mt(px(HEADER_BAR_HEIGHT_PX + 2.0))
            .mr(px(96.0))
            .w(px(240.0))
            .p_1p5()
            .rounded(px(8.0))
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(avatar_el)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(primary_name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(t.text_muted)
                                    .child(user_handle),
                            ),
                    ),
            )
            .child(div().my_1().mx_1().h(px(1.0)).bg(t.border))
            .child(
                div()
                    .id("gh-acct-repos")
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_primary)
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.github_account_menu_open = false;
                        this.open_github(cx);
                    }))
                    .child(render_mono_svg(ICON_GITHUB_SVG, 13.0, t.text_secondary))
                    .child("Browse Repositories"),
            )
            .child(
                div()
                    .id("gh-acct-profile")
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_primary)
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                        this.github_account_menu_open = false;
                        this.open_url_external(&profile_url, cx);
                    }))
                    .child(render_mono_svg(ICON_EXTERNAL_LINK_SVG, 13.0, t.text_secondary))
                    .child("Open GitHub Profile"),
            )
            .child(div().my_1().mx_1().h(px(1.0)).bg(t.border))
            .child(
                div()
                    .id("gh-acct-signout")
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.danger))
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.github_account_menu_open = false;
                        this.github_sign_out(cx);
                    }))
                    .child("Sign Out"),
            );

        Some(
            div()
                .id("gh-account-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_end()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _w, cx| {
                        this.github_account_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

fn header_icon_btn(
    id: &'static str,
    icon_svg: &'static [u8],
    size_px: f32,
    active: bool,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let icon_color = if !enabled {
        t.text_muted
    } else if active {
        t.text_primary
    } else {
        t.text_secondary
    };
    div()
        .id(id)
        .w(px(28.0))
        .h(px(28.0))
        .flex_shrink_0()
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |el| el.bg(t.bg_selected))
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(!active, |s| s.hover(|h| h.bg(t.bg_hover)))
                .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                    cx.stop_propagation();
                })
                .on_click(on_click)
        })
        .when(!enabled, |el| el.opacity(0.45))
        .child(render_mono_svg(icon_svg, size_px, icon_color))
}

fn theme_menu_row(
    id: &'static str,
    label: &'static str,
    swatch: Theme,
    checked: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(26.0))
        .px_2()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .cursor_pointer()
        .text_xs()
        .text_color(t.text_primary)
        .hover(|s| s.bg(t.bg_hover))
        .on_click(on_click)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .flex_shrink_0()
                        .rounded(px(3.0))
                        .when(checked, |el| el.bg(t.accent)),
                )
                .child(div().min_w_0().truncate().child(label)),
        )
        .child(
            div()
                .w(px(22.0))
                .h(px(14.0))
                .flex_shrink_0()
                .rounded(px(3.0))
                .overflow_hidden()
                .border_1()
                .border_color(t.border)
                .flex()
                .child(div().w(px(8.0)).h_full().bg(swatch.bg_panel))
                .child(div().flex_1().h_full().bg(swatch.bg_canvas)),
        )
}

fn menu_row(
    id: &'static str,
    label: &'static str,
    shortcut: &'static str,
    checked: bool,
    mono: SharedString,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(26.0))
        .px_2()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .cursor_pointer()
        .text_xs()
        .text_color(t.text_primary)
        .hover(|s| s.bg(t.bg_hover))
        .on_click(on_click)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .flex_shrink_0()
                        .rounded(px(3.0))
                        .when(checked, |el| el.bg(t.accent)),
                )
                .child(div().min_w_0().truncate().child(label)),
        )
        .when(!shortcut.is_empty(), |el| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_family(mono)
                    .text_color(t.text_muted)
                    .child(shortcut),
            )
        })
}

fn win_ctrl_btn(
    id: &'static str,
    icon_svg: &'static [u8],
    area: WindowControlArea,
    is_close: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(32.0))
        .h(px(28.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(t.text_secondary)
        .window_control_area(area)
        .hover(move |s| {
            if is_close {
                s.bg(gpui::rgba(0xe06c7544)).text_color(t.danger)
            } else {
                s.bg(t.bg_hover).text_color(t.text_primary)
            }
        })
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .on_click(on_click)
        .child(render_mono_svg(icon_svg, 12.0, t.text_secondary))
}

/// Thin invisible edge and corner handles enabling resize under Wayland/X11 CSD.
fn render_resize_handles(window: &Window) -> Vec<AnyElement> {
    if window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };

    let edge_px = WINDOW_SHADOW_PX;
    let corner_px = WINDOW_SHADOW_PX + 4.0;
    let mut handles = Vec::with_capacity(8);

    let make_handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .id(id)
            .absolute()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                window.start_window_resize(edge);
                cx.stop_propagation();
            })
    };

    if !tiling.top {
        handles.push(
            make_handle("resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown)
                .top_0()
                .left(px(corner_px))
                .right(px(corner_px))
                .h(px(edge_px))
                .into_any_element(),
        );
    }
    if !tiling.bottom {
        handles.push(
            make_handle(
                "resize-bottom",
                ResizeEdge::Bottom,
                CursorStyle::ResizeUpDown,
            )
            .bottom_0()
            .left(px(corner_px))
            .right(px(corner_px))
            .h(px(edge_px))
            .into_any_element(),
        );
    }
    if !tiling.left {
        handles.push(
            make_handle(
                "resize-left",
                ResizeEdge::Left,
                CursorStyle::ResizeLeftRight,
            )
            .left_0()
            .top(px(corner_px))
            .bottom(px(corner_px))
            .w(px(edge_px))
            .into_any_element(),
        );
    }
    if !tiling.right {
        handles.push(
            make_handle(
                "resize-right",
                ResizeEdge::Right,
                CursorStyle::ResizeLeftRight,
            )
            .right_0()
            .top(px(corner_px))
            .bottom(px(corner_px))
            .w(px(edge_px))
            .into_any_element(),
        );
    }
    if !tiling.top && !tiling.left {
        handles.push(
            make_handle(
                "resize-top-left",
                ResizeEdge::TopLeft,
                CursorStyle::ResizeUpLeftDownRight,
            )
            .top_0()
            .left_0()
            .w(px(corner_px))
            .h(px(corner_px))
            .into_any_element(),
        );
    }
    if !tiling.top && !tiling.right {
        handles.push(
            make_handle(
                "resize-top-right",
                ResizeEdge::TopRight,
                CursorStyle::ResizeUpRightDownLeft,
            )
            .top_0()
            .right_0()
            .w(px(corner_px))
            .h(px(corner_px))
            .into_any_element(),
        );
    }
    if !tiling.bottom && !tiling.left {
        handles.push(
            make_handle(
                "resize-bottom-left",
                ResizeEdge::BottomLeft,
                CursorStyle::ResizeUpRightDownLeft,
            )
            .bottom_0()
            .left_0()
            .w(px(corner_px))
            .h(px(corner_px))
            .into_any_element(),
        );
    }
    if !tiling.bottom && !tiling.right {
        handles.push(
            make_handle(
                "resize-bottom-right",
                ResizeEdge::BottomRight,
                CursorStyle::ResizeUpLeftDownRight,
            )
            .bottom_0()
            .right_0()
            .w(px(corner_px))
            .h(px(corner_px))
            .into_any_element(),
        );
    }

    handles
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let decorations = window.window_decorations();
        let is_full = window.is_maximized() || window.is_fullscreen();
        let client_tiling = match decorations {
            Decorations::Client { tiling } if !is_full => Some(tiling),
            _ => None,
        };
        let corner_radii = match client_tiling {
            Some(tiling) => {
                let r = px(WINDOW_RADIUS_PX);
                let z = px(0.0);
                Corners {
                    top_left: if !(tiling.top || tiling.left) { r } else { z },
                    top_right: if !(tiling.top || tiling.right) { r } else { z },
                    bottom_right: if !(tiling.bottom || tiling.right) { r } else { z },
                    bottom_left: if !(tiling.bottom || tiling.left) { r } else { z },
                }
            }
            None => Corners::all(px(0.0)),
        };
        if let Some(tiling) = client_tiling {
            if !tiling.is_tiled() {
                window.set_client_inset(px(WINDOW_SHADOW_PX));
            } else {
                window.set_client_inset(px(0.0));
            }
        } else {
            window.set_client_inset(px(0.0));
        }
        window.set_client_corner_radii(corner_radii);

        let h_inset = match client_tiling {
            Some(tiling) => {
                let l = if !tiling.left { WINDOW_SHADOW_PX } else { 0.0 };
                let r = if !tiling.right { WINDOW_SHADOW_PX } else { 0.0 };
                l + r
            }
            None => 0.0,
        };
        let vw = (f32::from(window.viewport_size().width) - h_inset).max(200.0);
        let sidebar_w = if self.sidebar_visible {
            crate::theme::SIDEBAR_WIDTH_PX
        } else {
            0.0
        };
        let preview_w = if self.preview_visible {
            crate::theme::PREVIEW_WIDTH_PX
        } else {
            0.0
        };
        let git_w = if self.git_panel_visible && self.git_snapshot.is_some() {
            crate::theme::GIT_PANEL_WIDTH_PX
        } else {
            0.0
        };
        let avail = (vw - sidebar_w - preview_w - git_w - 24.0).max(200.0);
        let pane_w = if self.split_enabled {
            (avail - 1.0) / 2.0
        } else {
            avail
        };
        let zoom = self.grid_zoom();
        self.last_grid_cols = (pane_w / zoom.tile_min_w).floor().clamp(2.0, 12.0) as usize;
        let git_input_active = self.git_panel_visible
            && self.git_snapshot.is_some()
            && (self.git_panel.branch_picker_open || self.git_panel.editing_commit);
        let inner_context = if self.input_mode.is_active()
            || git_input_active
            || self
                .file_chooser
                .as_ref()
                .is_some_and(|fc| fc.editing_filename)
            || self.github_login_modal.is_some()
            || self.github_clone_modal.is_some()
            || self.gdrive_login_modal.is_some()
            || self.auth_modal.is_some()
            || self.fuzzy_finder.is_some()
            || self.command_palette.is_some()
        {
            "ScribaInput"
        } else {
            "FilePane"
        };

        let mut panes_row = div().flex_1().min_h_0().w_full().flex().overflow_hidden();
        panes_row = panes_row.child(render_pane(self, PaneId::Left, cx));
        if self.split_enabled {
            panes_row = panes_row
                .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(t.border))
                .child(render_pane(self, PaneId::Right, cx));
        }
        if let Some(preview) = render_preview_pane(self) {
            panes_row = panes_row.child(preview);
        }
        if let Some(git_panel) = render_git_panel(self, cx) {
            panes_row = panes_row.child(git_panel);
        }

        let tab_strip = self.render_tab_strip(cx);
        let toast_overlay = render_toast(self, cx);
        let right_col = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .when_some(tab_strip, |el, bar| el.child(bar))
            .child(panes_row)
            .when_some(toast_overlay, |el, ov| el.child(ov));

        let mut content = div().flex_1().min_h_0().w_full().flex().overflow_hidden();
        if self.sidebar_visible {
            content = content.child(render_sidebar(self, cx));
        }
        content = content.child(right_col);

        let ops_drawer = render_ops_drawer(self, cx);
        let conflict_modal = render_conflict_modal(self, cx);
        let open_with_modal = render_open_with_modal(self, cx);
        let auth_modal = render_auth_modal(self, cx);
        let github_login_modal = render_github_login_modal(self, cx);
        let github_clone_modal = render_clone_modal(self, cx);
        let gdrive_login_modal = render_gdrive_login_modal(self, cx);
        let name_dialog = render_name_dialog(self, cx);
        let properties_modal = render_properties_modal(self, cx);
        let context_menu_overlay = render_context_menu(self, window, cx);
        let fuzzy_overlay = render_fuzzy_finder(self, cx);
        let palette_overlay = render_command_palette(self, cx);
        let app_menu_overlay = self.render_app_menu(cx);
        let sort_menu_overlay = self.render_sort_menu(cx);
        let github_account_menu = self.render_github_account_menu(cx);

        let workspace = div()
            .id("scriba-workspace")
            .relative()
            .size_full()
            .bg(t.bg_canvas)
            .text_color(t.text_primary)
            .font_family(self.services.ui_font.clone())
            .flex()
            .flex_col()
            .overflow_hidden()
            .when_some(client_tiling, |el, tiling| {
                let shadow_alpha = if t.is_dark { 0.45 } else { 0.22 };
                el.border_color(t.border)
                    .when(!tiling.top, |el| el.border_t_1())
                    .when(!tiling.bottom, |el| el.border_b_1())
                    .when(!tiling.left, |el| el.border_l_1())
                    .when(!tiling.right, |el| el.border_r_1())
                    .rounded_tl(corner_radii.top_left)
                    .rounded_tr(corner_radii.top_right)
                    .rounded_br(corner_radii.bottom_right)
                    .rounded_bl(corner_radii.bottom_left)
                    .when(!tiling.is_tiled(), |el| {
                        el.shadow(vec![
                            BoxShadow::new(
                                px(0.0),
                                px(2.0),
                                Hsla {
                                    h: 0.0,
                                    s: 0.0,
                                    l: 0.0,
                                    a: shadow_alpha,
                                },
                            )
                            .blur_radius(px(10.0)),
                        ])
                    })
            })
            .child(self.render_header_bar(window, cx))
            .child(
                div()
                    .id("scriba-pane-host")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .key_context(inner_context)
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::on_move_down))
                    .on_action(cx.listener(Self::on_move_up))
                    .on_action(cx.listener(Self::on_move_left))
                    .on_action(cx.listener(Self::on_move_right))
                    .on_action(cx.listener(Self::on_select_down))
                    .on_action(cx.listener(Self::on_select_up))
                    .on_action(cx.listener(Self::on_select_left))
                    .on_action(cx.listener(Self::on_select_right))
                    .on_action(cx.listener(Self::on_select_all))
                    .on_action(cx.listener(Self::on_toggle_select))
                    .on_action(cx.listener(Self::on_jump_top))
                    .on_action(cx.listener(Self::on_jump_bottom))
                    .on_action(cx.listener(Self::on_page_up))
                    .on_action(cx.listener(Self::on_page_down))
                    .on_action(cx.listener(Self::on_open_selected))
                    .on_action(cx.listener(Self::on_open_with_modal))
                    .on_action(cx.listener(Self::on_open_properties))
                    .on_action(cx.listener(Self::on_go_parent))
                    .on_action(cx.listener(Self::on_focus_next_pane))
                    .on_action(cx.listener(Self::on_copy_selected))
                    .on_action(cx.listener(Self::on_cut_selected))
                    .on_action(cx.listener(Self::on_paste_here))
                    .on_action(cx.listener(Self::on_trash_selected))
                    .on_action(cx.listener(Self::on_delete_permanent))
                    .on_action(cx.listener(Self::on_extract_selected))
                    .child(content),
            )
            .when_some(ops_drawer, |el, drawer| el.child(drawer))
            .when_some(render_file_chooser_footer(self, window, cx), |el, bar| {
                el.child(bar)
            })
            .child(render_status_bar(self))
            .when_some(conflict_modal, |el, m| el.child(m))
            .when_some(open_with_modal, |el, m| el.child(m))
            .when_some(auth_modal, |el, m| el.child(m))
            .when_some(github_login_modal, |el, m| el.child(m))
            .when_some(github_clone_modal, |el, m| el.child(m))
            .when_some(gdrive_login_modal, |el, m| el.child(m))
            .when_some(name_dialog, |el, m| el.child(m))
            .when_some(properties_modal, |el, m| el.child(m))
            .when_some(fuzzy_overlay, |el, m| el.child(m))
            .when_some(palette_overlay, |el, m| el.child(m))
            .when_some(app_menu_overlay, |el, m| el.child(m))
            .when_some(sort_menu_overlay, |el, m| el.child(m))
            .when_some(github_account_menu, |el, m| el.child(m))
            .when_some(context_menu_overlay, |el, m| el.child(m));

        div()
            .relative()
            .size_full()
            .bg(transparent_black())
            .key_context("ScribaWorkspace")
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| {
                this.update_graph_drag(ev, cx);
                this.update_marquee(ev, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _w, cx| {
                    this.finish_graph_drag(cx);
                    this.finish_marquee(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _w, cx| {
                    this.finish_graph_drag(cx);
                    this.finish_marquee(cx);
                }),
            )
            .on_key_down(cx.listener(Self::on_input_key_down))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_toggle_split))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_preview))
            .on_action(cx.listener(Self::on_toggle_git_panel))
            .on_action(cx.listener(Self::on_open_fuzzy_finder))
            .on_action(cx.listener(Self::on_open_command_palette))
            .on_action(cx.listener(Self::on_start_filter))
            .on_action(cx.listener(Self::on_focus_path_bar))
            .on_action(cx.listener(Self::on_new_window))
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_toggle_hidden))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_open_in_terminal))
            .on_action(cx.listener(Self::on_compress_zip))
            .on_action(cx.listener(Self::on_compress_tar_gz))
            .on_action(cx.listener(Self::on_rename_selected))
            .on_action(cx.listener(Self::on_cancel_mode))
            .on_action(cx.listener(Self::on_sort_by_name))
            .on_action(cx.listener(Self::on_sort_by_size))
            .on_action(cx.listener(Self::on_sort_by_modified))
            .on_action(cx.listener(Self::on_sort_by_kind))
            .on_action(cx.listener(Self::on_toggle_folders_first))
            .on_action(cx.listener(Self::on_pin_bookmark))
            .on_action(cx.listener(Self::on_set_view_list))
            .on_action(cx.listener(Self::on_set_view_grid))
            .on_action(cx.listener(Self::on_set_view_graph))
            .on_action(cx.listener(Self::on_grid_zoom_in))
            .on_action(cx.listener(Self::on_grid_zoom_out))
            .on_action(cx.listener(Self::on_grid_zoom_reset))
            .when_some(client_tiling, |el, tiling| {
                let pad = px(WINDOW_SHADOW_PX);
                el.when(!tiling.top, |el| el.pt(pad))
                    .when(!tiling.bottom, |el| el.pb(pad))
                    .when(!tiling.left, |el| el.pl(pad))
                    .when(!tiling.right, |el| el.pr(pad))
            })
            .child(workspace)
            .children(render_resize_handles(window))
    }
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let after_colon = json[start..].trim_start().strip_prefix(':')?.trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return (!out.is_empty()).then_some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn resolve_theme(mode: ThemeMode, appearance: PortalAppearance) -> Theme {
    let base = match mode {
        ThemeMode::Auto => match appearance.color_scheme {
            PortalThemePreference::PreferLight => Theme::pure_light(),
            PortalThemePreference::PreferDark | PortalThemePreference::Default => {
                Theme::carbon_dark()
            }
        },
        other => Theme::for_mode(other),
    };
    base.with_system_accent(appearance.accent_color)
}

fn is_gvfs_writable_scheme(scheme: &str) -> bool {
    matches!(
        scheme,
        "mtp" | "smb" | "sftp" | "dav" | "davs" | "gphoto2" | "admin" | "ftp" | "ftps"
    )
}

/// Cross-device local drops (e.g., to a USB stick) and cross-scheme drops default to Copy
/// (matching Nautilus/GIO behavior), while same-device local drops default to Move.
fn should_default_drop_to_copy(sources: &[ScribaUri], dest_dir: &ScribaUri) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(dest_path) = dest_dir.to_local_path() else {
        return true;
    };
    let Ok(dest_meta) = std::fs::metadata(&dest_path) else {
        return true;
    };
    let dest_dev = dest_meta.dev();
    sources.iter().any(|src| {
        let Some(src_path) = src.to_local_path() else {
            return true;
        };
        std::fs::symlink_metadata(&src_path)
            .map(|m| m.dev() != dest_dev)
            .unwrap_or(true)
    })
}
