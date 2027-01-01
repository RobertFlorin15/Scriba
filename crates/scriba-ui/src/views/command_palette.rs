use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};

use crate::views::workspace_view::WorkspaceView;

/// Identifiers for every command exposed in the `Ctrl+Shift+P` Command Palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteCommandId {
    ToggleSplit,
    ToggleSidebar,
    TogglePreview,
    ToggleGitPanel,
    ToggleHidden,
    ToggleTheme,
    ThemeAuto,
    ThemeCarbonDark,
    ThemeSlateDark,
    ThemePureLight,
    ThemePaperLight,
    ViewList,
    ViewGrid,
    ViewGraph,
    GridZoomIn,
    GridZoomOut,
    GridZoomReset,
    NewWindow,
    NewTab,
    CloseTab,
    NewFolder,
    NewFile,
    OpenInTerminal,
    OpenProperties,
    CompressZip,
    CompressTarGz,
    Rename,
    PinBookmark,
    OpenTrash,
    OpenGitHub,
    GitHubSignIn,
    OpenGoogleDrive,
    GoogleDriveSignIn,
    OpenWith,
    Refresh,
    Copy,
    Cut,
    Paste,
    Trash,
    Extract,
    SortNameAsc,
    SortNameDesc,
    SortModifiedDesc,
    SortModifiedAsc,
    SortSize,
    SortType,
    ToggleFoldersFirst,
    FuzzyFinder,
}

#[derive(Clone, Copy, Debug)]
pub struct PaletteCommand {
    pub id: PaletteCommandId,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub const COMMANDS: &[PaletteCommand] = &[
    PaletteCommand { id: PaletteCommandId::FuzzyFinder, label: "Find File in Folder", shortcut: "Ctrl+P" },
    PaletteCommand { id: PaletteCommandId::ToggleSplit, label: "Toggle Dual-Pane Split", shortcut: "Ctrl+\\" },
    PaletteCommand { id: PaletteCommandId::ToggleSidebar, label: "Toggle Sidebar", shortcut: "Ctrl+B" },
    PaletteCommand { id: PaletteCommandId::TogglePreview, label: "Toggle Quick Preview", shortcut: "F4" },
    PaletteCommand { id: PaletteCommandId::ToggleGitPanel, label: "Toggle Git Panel", shortcut: "Ctrl+G" },
    PaletteCommand { id: PaletteCommandId::ToggleHidden, label: "Toggle Hidden Files", shortcut: "Ctrl+H" },
    PaletteCommand { id: PaletteCommandId::ToggleTheme, label: "Toggle Dark / Light Theme", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ThemeAuto, label: "Theme: Auto (System)", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ThemeCarbonDark, label: "Theme: Carbon Dark", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ThemeSlateDark, label: "Theme: Slate Dark", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ThemePureLight, label: "Theme: Pure Light", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ThemePaperLight, label: "Theme: Paper Light", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ViewGrid, label: "View: Grid Mode", shortcut: "Ctrl+1" },
    PaletteCommand { id: PaletteCommandId::ViewList, label: "View: List Mode", shortcut: "Ctrl+2" },
    PaletteCommand { id: PaletteCommandId::ViewGraph, label: "View: Graph Mode", shortcut: "Ctrl+3" },
    PaletteCommand { id: PaletteCommandId::GridZoomIn, label: "Grid: Zoom In", shortcut: "Ctrl++" },
    PaletteCommand { id: PaletteCommandId::GridZoomOut, label: "Grid: Zoom Out", shortcut: "Ctrl+-" },
    PaletteCommand { id: PaletteCommandId::GridZoomReset, label: "Grid: Reset Zoom (100%)", shortcut: "Ctrl+0" },
    PaletteCommand { id: PaletteCommandId::NewWindow, label: "New Window", shortcut: "Ctrl+N" },
    PaletteCommand { id: PaletteCommandId::NewTab, label: "New Tab", shortcut: "Ctrl+T" },
    PaletteCommand { id: PaletteCommandId::CloseTab, label: "Close Tab", shortcut: "Ctrl+W" },
    PaletteCommand { id: PaletteCommandId::NewFolder, label: "Create New Folder", shortcut: "Ctrl+Shift+N" },
    PaletteCommand { id: PaletteCommandId::NewFile, label: "Create New File", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::OpenInTerminal, label: "Open in Terminal", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::CompressZip, label: "Compress to .zip", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::CompressTarGz, label: "Compress to .tar.gz", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::OpenProperties, label: "Properties…", shortcut: "Alt+Enter" },
    PaletteCommand { id: PaletteCommandId::Rename, label: "Rename Selected", shortcut: "F2" },
    PaletteCommand { id: PaletteCommandId::Copy, label: "Copy Selected", shortcut: "Ctrl+C" },
    PaletteCommand { id: PaletteCommandId::Cut, label: "Cut Selected", shortcut: "Ctrl+X" },
    PaletteCommand { id: PaletteCommandId::Paste, label: "Paste Here", shortcut: "Ctrl+V" },
    PaletteCommand { id: PaletteCommandId::Trash, label: "Move to Trash", shortcut: "Delete" },
    PaletteCommand { id: PaletteCommandId::Extract, label: "Extract Archive Here", shortcut: "Ctrl+E" },
    PaletteCommand { id: PaletteCommandId::OpenWith, label: "Open With Application…", shortcut: "Shift+Enter" },
    PaletteCommand { id: PaletteCommandId::PinBookmark, label: "Pin / Unpin GTK Bookmark", shortcut: "Ctrl+Shift+D" },
    PaletteCommand { id: PaletteCommandId::OpenTrash, label: "Open Trash", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::OpenGitHub, label: "Open GitHub Repositories", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::GitHubSignIn, label: "GitHub: Sign In / Account", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::OpenGoogleDrive, label: "Open Google Drive", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::GoogleDriveSignIn, label: "Google Drive: Sign In / Account", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortNameAsc, label: "Sort: A–Z (Name)", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortNameDesc, label: "Sort: Z–A (Name)", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortModifiedDesc, label: "Sort: Last Modified", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortModifiedAsc, label: "Sort: First Modified", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortSize, label: "Sort: Size", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::SortType, label: "Sort: Type", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::ToggleFoldersFirst, label: "Sort: Toggle Folders Before Files", shortcut: "" },
    PaletteCommand { id: PaletteCommandId::Refresh, label: "Refresh Directory", shortcut: "F5 / Ctrl+R" },
];

#[derive(Clone, Debug, Default)]
pub struct CommandPaletteState {
    pub query: String,
    pub selected: usize,
}

impl CommandPaletteState {
    pub fn filtered(&self) -> Vec<PaletteCommand> {
        let q = self.query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return COMMANDS.to_vec();
        }
        COMMANDS
            .iter()
            .copied()
            .filter(|c| c.label.to_ascii_lowercase().contains(&q))
            .collect()
    }
}

const VISIBLE_PALETTE_ROWS: usize = 12;

pub fn render_command_palette(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let state = view.command_palette.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let items = state.filtered();
    let total = items.len();
    let selected_clamped = state.selected.min(total.saturating_sub(1));
    let win_start = selected_clamped.saturating_sub(VISIBLE_PALETTE_ROWS - 1);
    let win_end = (win_start + VISIBLE_PALETTE_ROWS).min(total);

    let mut rows = div().flex().flex_col().gap_0p5().max_h(px(340.0)).overflow_hidden();
    for (ix, cmd) in items[win_start..win_end].iter().enumerate() {
        let abs_ix = win_start + ix;
        let selected = abs_ix == selected_clamped;
        let cmd_id = cmd.id;
        rows = rows.child(
            div()
                .id(SharedString::from(format!("cmd-{abs_ix}")))
                .h(px(26.0))
                .px_2p5()
                .rounded(px(3.0))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .text_xs()
                .when(selected, |el| el.bg(t.bg_selected).text_color(t.text_primary))
                .when(!selected, |el| {
                    el.text_color(t.text_secondary)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .on_click(cx.listener(move |this, _e, w, cx| {
                    this.command_palette = None;
                    this.run_palette_command(cmd_id, w, cx);
                }))
                .child(cmd.label)
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_color(t.text_muted)
                        .child(cmd.shortcut),
                ),
        );
    }

    let counter = (total > 0).then(|| format!("{}/{total}", selected_clamped + 1));

    Some(
        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000077))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.command_palette = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("palette-card")
                    .w(px(520.0))
                    .p_2()
                    .rounded(px(6.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .h(px(28.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(t.bg_input)
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .font_family(mono)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.text_primary)
                                    .child(format!("> {}▏", state.query)),
                            )
                            .when_some(counter, |el, c| {
                                el.child(div().flex_shrink_0().text_color(t.text_muted).child(c))
                            }),
                    )
                    .child(rows),
            )
            .into_any_element(),
    )
}
