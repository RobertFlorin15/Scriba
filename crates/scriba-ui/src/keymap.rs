use gpui::{App, KeyBinding, actions};

actions!(
    scriba,
    [
        MoveUp,
        MoveDown,
        JumpTop,
        JumpBottom,
        PageUp,
        PageDown,
        OpenSelected,
        GoParent,
        GoBack,
        GoForward,
        ToggleHidden,
        ToggleSplitPane,
        FocusNextPane,
        ToggleSidebar,
        FocusPathBar,
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        Refresh,
        StartFilter,
        CancelMode,
        SortByName,
        SortBySize,
        SortByModified,
        NewFolder,
        RenameSelected,
        Quit,
    ]
);

/// Registers default desktop and Vim-style keybindings scoped by key context.
///
/// `"FilePane"` bindings are automatically inactive while `"ScribaInput"` is active
/// so single-letter keys (`j`, `k`, `h`, `l`, `.`, `/`) never swallow typed characters.
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        // Workspace-wide shortcuts
        KeyBinding::new("ctrl-q", Quit, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-\\", ToggleSplitPane, Some("ScribaWorkspace")),
        KeyBinding::new("f3", ToggleSplitPane, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-b", ToggleSidebar, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-l", FocusPathBar, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-t", NewTab, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-w", CloseTab, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-tab", NextTab, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("ScribaWorkspace")),
        KeyBinding::new("f5", Refresh, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-r", Refresh, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-h", ToggleHidden, Some("ScribaWorkspace")),
        KeyBinding::new("ctrl-shift-n", NewFolder, Some("ScribaWorkspace")),
        KeyBinding::new("f2", RenameSelected, Some("ScribaWorkspace")),
        KeyBinding::new("alt-left", GoBack, Some("ScribaWorkspace")),
        KeyBinding::new("alt-right", GoForward, Some("ScribaWorkspace")),
        KeyBinding::new("escape", CancelMode, Some("ScribaWorkspace")),
        // File pane navigation (standard + Vim)
        KeyBinding::new("down", MoveDown, Some("FilePane")),
        KeyBinding::new("j", MoveDown, Some("FilePane")),
        KeyBinding::new("up", MoveUp, Some("FilePane")),
        KeyBinding::new("k", MoveUp, Some("FilePane")),
        KeyBinding::new("left", GoParent, Some("FilePane")),
        KeyBinding::new("h", GoParent, Some("FilePane")),
        KeyBinding::new("backspace", GoParent, Some("FilePane")),
        KeyBinding::new("right", OpenSelected, Some("FilePane")),
        KeyBinding::new("l", OpenSelected, Some("FilePane")),
        KeyBinding::new("enter", OpenSelected, Some("FilePane")),
        KeyBinding::new("home", JumpTop, Some("FilePane")),
        KeyBinding::new("g", JumpTop, Some("FilePane")),
        KeyBinding::new("end", JumpBottom, Some("FilePane")),
        KeyBinding::new("shift-g", JumpBottom, Some("FilePane")),
        KeyBinding::new("pageup", PageUp, Some("FilePane")),
        KeyBinding::new("ctrl-u", PageUp, Some("FilePane")),
        KeyBinding::new("pagedown", PageDown, Some("FilePane")),
        KeyBinding::new("ctrl-d", PageDown, Some("FilePane")),
        KeyBinding::new(".", ToggleHidden, Some("FilePane")),
        KeyBinding::new("/", StartFilter, Some("FilePane")),
        KeyBinding::new("tab", FocusNextPane, Some("FilePane")),
    ]);
}
