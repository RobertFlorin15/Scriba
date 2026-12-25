use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AsyncApp, Context, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement,
    Styled, Task, WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use scriba_core::{
    Bookmark, ScribaUri, SortField, UserDirs, compute_visible_indices,
};

use crate::AppServices;
use crate::keymap::{
    CancelMode, CloseTab, FocusNextPane, FocusPathBar, GoBack, GoForward, GoParent, JumpBottom,
    JumpTop, MoveDown, MoveUp, NewFolder, NewTab, NextTab, OpenSelected, PageDown, PageUp, PrevTab,
    Quit, Refresh, RenameSelected, SortByModified, SortByName, SortBySize, StartFilter,
    ToggleHidden, ToggleSidebar, ToggleSplitPane,
};
use crate::state::{InputMode, PaneId, PaneState, TabState};
use crate::theme::{TAB_BAR_HEIGHT_PX, Theme};
use crate::views::pane_view::render_pane;
use crate::views::sidebar::render_sidebar;
use crate::views::status_bar::render_status_bar;

const PAGE_STEP: usize = 24;

/// Root GPUI view coordinating sidebar, multi-tab dual-pane browser, async VFS
/// streams, live directory watchers, and Vim/desktop keyboard navigation.
pub struct WorkspaceView {
    pub services: AppServices,
    pub theme: Theme,
    pub focus_handle: FocusHandle,
    pub sidebar_visible: bool,
    pub split_enabled: bool,
    pub active_pane: PaneId,
    pub left_pane: PaneState,
    pub right_pane: PaneState,
    pub user_dirs: UserDirs,
    pub bookmarks: Vec<Bookmark>,
    pub input_mode: InputMode,
    pub status_message: Option<String>,
    _bookmarks_watch_task: Task<()>,
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceView {
    pub fn new(services: AppServices, initial_uri: ScribaUri, cx: &mut Context<Self>) -> Self {
        let user_dirs = services.interop.user_dirs();
        let bookmarks = services.interop.read_bookmarks().unwrap_or_default();
        let bookmarks_rx = services.interop.watch_bookmarks();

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

        let mut view = Self {
            services,
            theme: Theme::zed_dark(),
            focus_handle: cx.focus_handle(),
            sidebar_visible: true,
            split_enabled: false,
            active_pane: PaneId::Left,
            left_pane: PaneState::new(PaneId::Left, initial_uri.clone()),
            right_pane: PaneState::new(PaneId::Right, initial_uri.clone()),
            user_dirs,
            bookmarks,
            input_mode: InputMode::None,
            status_message: None,
            _bookmarks_watch_task: bookmarks_watch_task,
        };

        view.navigate_pane(PaneId::Left, initial_uri, false, cx);
        view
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

    /// Navigates a pane's active tab to `uri`, streaming batches off the main thread.
    pub fn navigate_pane(
        &mut self,
        pane_id: PaneId,
        uri: ScribaUri,
        push_history: bool,
        cx: &mut Context<Self>,
    ) {
        let prev_selected = {
            let tab = self.pane_state(pane_id).tab();
            if tab.uri == uri {
                tab.model.selected_uri()
            } else {
                None
            }
        };

        let load_gen = {
            let pane = self.pane_state_mut(pane_id);
            let next_gen = pane.next_load_gen();
            let tab = pane.tab_mut();
            if push_history && tab.uri != uri {
                let prev = std::mem::replace(&mut tab.uri, uri.clone());
                tab.back_stack.push(prev);
                tab.forward_stack.clear();
                tab.model.filter.query.clear();
            } else {
                tab.uri = uri.clone();
            }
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
                            view.schedule_sort(pane_id, prev_selected.clone(), cx);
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
                            pane.tab_mut().model.error = Some(err.to_string());
                            cx.notify();
                        });
                        return;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                let pane = view.pane_state_mut(pane_id);
                if pane.load_gen != load_gen {
                    return;
                }
                pane.tab_mut().model.loading = false;
                view.schedule_sort(pane_id, prev_selected.clone(), cx);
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
        cx.notify();
    }

    /// Recomputes `visible_indices` on GPUI's `BackgroundExecutor`.
    pub fn schedule_sort(
        &mut self,
        pane_id: PaneId,
        preserve_uri: Option<ScribaUri>,
        cx: &mut Context<Self>,
    ) {
        let (sort_gen, entries, sort, filter) = {
            let pane = self.pane_state_mut(pane_id);
            let sort_gen = pane.next_sort_gen();
            let model = &pane.tab().model;
            (
                sort_gen,
                model.entries.clone(),
                model.sort,
                model.filter.clone(),
            )
        };

        let bg = cx.background_executor().clone();
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let indices = bg
                .spawn(async move { compute_visible_indices(&entries, &sort, &filter) })
                .await;
            let _ = this.update(cx, |view, cx| {
                let pane = view.pane_state_mut(pane_id);
                if pane.sort_gen != sort_gen {
                    return;
                }
                let model = &mut pane.tab_mut().model;
                let target_uri = preserve_uri.or_else(|| model.selected_uri());
                model.visible_indices = indices;
                if let Some(uri) = target_uri {
                    model.select_uri(&uri);
                } else {
                    model.clamp_selection();
                }
                cx.notify();
            });
        });

        self.pane_state_mut(pane_id).sort_task = Some(task);
    }

    pub fn set_sort_field(&mut self, pane_id: PaneId, field: SortField, cx: &mut Context<Self>) {
        self.pane_state_mut(pane_id)
            .tab_mut()
            .model
            .set_sort_field(field);
        self.schedule_sort(pane_id, None, cx);
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let tab = self.pane_state_mut(pane_id).tab_mut();
        let len = tab.model.visible_indices.len();
        if len == 0 {
            return;
        }
        let current = tab.model.selected_row.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, (len - 1) as isize) as usize;
        tab.model.selected_row = Some(next);
        tab.scroll_handle
            .scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn jump_to(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = self.pane_state_mut(self.active_pane).tab_mut();
        let len = tab.model.visible_indices.len();
        if len == 0 {
            return;
        }
        let target = index.min(len - 1);
        tab.model.selected_row = Some(target);
        tab.scroll_handle
            .scroll_to_item(target, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let entry = self
            .pane_state(pane_id)
            .tab()
            .model
            .selected_entry()
            .cloned();
        let Some(entry) = entry else {
            return;
        };
        if entry.is_dir_like() {
            self.navigate_pane(pane_id, entry.uri, true, cx);
        } else {
            self.status_message = Some(format!(
                "Selected {} (app launch via gio::AppInfo lands in Phase 2)",
                entry.name
            ));
            cx.notify();
        }
    }

    fn go_parent(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let current_uri = self.pane_state(pane_id).tab().uri.clone();
        if let Some(parent) = current_uri.parent() {
            self.navigate_pane(pane_id, parent, true, cx);
        }
    }

    fn commit_input(&mut self, cx: &mut Context<Self>) {
        let mode = std::mem::replace(&mut self.input_mode, InputMode::None);
        let pane_id = self.active_pane;
        match mode {
            InputMode::None => {}
            InputMode::Filter { .. } => {
                // Keep filter active until cleared or Esc pressed.
                cx.notify();
            }
            InputMode::PathEdit { buffer } => {
                match ScribaUri::parse(&buffer) {
                    Ok(uri) => self.navigate_pane(pane_id, uri, true, cx),
                    Err(err) => {
                        self.status_message = Some(format!("Invalid path: {err}"));
                        cx.notify();
                    }
                }
            }
            InputMode::NewFolder { buffer } => {
                let name = buffer.trim().to_string();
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
                                view.status_message = Some(format!("Created folder '{name}'"));
                                let cur = view.pane_state(pane_id).tab().uri.clone();
                                view.navigate_pane(pane_id, cur, false, cx);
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
            InputMode::Rename { target, buffer } => {
                let name = buffer.trim().to_string();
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
                                view.status_message = Some(format!("Renamed to '{name}'"));
                                let cur = view.pane_state(pane_id).tab().uri.clone();
                                view.navigate_pane(pane_id, cur, false, cx);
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input_mode.is_active() {
            return;
        }
        let key = ev.keystroke.key.as_str();
        let mods = ev.keystroke.modifiers;

        match key {
            "escape" => {
                if matches!(self.input_mode, InputMode::Filter { .. }) {
                    self.pane_state_mut(self.active_pane)
                        .tab_mut()
                        .model
                        .filter
                        .query
                        .clear();
                    self.schedule_sort(self.active_pane, None, cx);
                }
                self.input_mode = InputMode::None;
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                self.commit_input(cx);
                cx.stop_propagation();
            }
            "backspace" => {
                if let Some(buf) = self.input_mode.buffer_mut() {
                    buf.pop();
                    if let InputMode::Filter { buffer } = &self.input_mode {
                        let q = buffer.clone();
                        self.pane_state_mut(self.active_pane)
                            .tab_mut()
                            .model
                            .filter
                            .query = q;
                        self.schedule_sort(self.active_pane, None, cx);
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "u" if mods.control => {
                if let Some(buf) = self.input_mode.buffer_mut() {
                    buf.clear();
                    if matches!(self.input_mode, InputMode::Filter { .. }) {
                        self.pane_state_mut(self.active_pane)
                            .tab_mut()
                            .model
                            .filter
                            .query
                            .clear();
                        self.schedule_sort(self.active_pane, None, cx);
                    }
                    cx.notify();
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
                            self.pane_state_mut(self.active_pane)
                                .tab_mut()
                                .model
                                .filter
                                .query = q;
                            self.schedule_sort(self.active_pane, None, cx);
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
        self.move_selection(1, cx);
    }

    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    fn on_jump_top(&mut self, _: &JumpTop, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to(0, cx);
    }

    fn on_jump_bottom(&mut self, _: &JumpBottom, _: &mut Window, cx: &mut Context<Self>) {
        let len = self.active_pane_state().tab().model.visible_indices.len();
        self.jump_to(len.saturating_sub(1), cx);
    }

    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-(PAGE_STEP as isize), cx);
    }

    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(PAGE_STEP as isize, cx);
    }

    fn on_open_selected(&mut self, _: &OpenSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.open_selected(cx);
    }

    fn on_go_parent(&mut self, _: &GoParent, _: &mut Window, cx: &mut Context<Self>) {
        self.go_parent(cx);
    }

    fn on_go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let next = {
            let tab = self.pane_state_mut(pane_id).tab_mut();
            let prev = tab.back_stack.pop();
            if let Some(ref p) = prev {
                let current = tab.uri.clone();
                tab.forward_stack.push(current);
                let _ = p;
            }
            prev
        };
        if let Some(uri) = next {
            self.navigate_pane(pane_id, uri, false, cx);
        }
    }

    fn on_go_forward(&mut self, _: &GoForward, _: &mut Window, cx: &mut Context<Self>) {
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
        }
    }

    fn on_toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let hidden = {
            let model = &mut self.pane_state_mut(pane_id).tab_mut().model;
            model.filter.show_hidden = !model.filter.show_hidden;
            model.filter.show_hidden
        };
        self.status_message = Some(if hidden {
            "Showing hidden files".into()
        } else {
            "Hiding dotfiles".into()
        });
        self.schedule_sort(pane_id, None, cx);
    }

    fn on_toggle_split(&mut self, _: &ToggleSplitPane, _: &mut Window, cx: &mut Context<Self>) {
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
            self.active_pane = self.active_pane.other();
            cx.notify();
        }
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    fn on_focus_path_bar(&mut self, _: &FocusPathBar, _: &mut Window, cx: &mut Context<Self>) {
        let buf = self.active_pane_state().tab().uri.display_path();
        self.input_mode = InputMode::PathEdit { buffer: buf };
        cx.notify();
    }

    fn on_new_tab(&mut self, _: &NewTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let uri = self.pane_state(pane_id).tab().uri.clone();
        let pane = self.pane_state_mut(pane_id);
        pane.tabs.push(TabState::new(uri.clone()));
        pane.active_tab = pane.tabs.len() - 1;
        self.navigate_pane(pane_id, uri, false, cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let pane = self.pane_state_mut(pane_id);
        if pane.tabs.len() <= 1 {
            return;
        }
        pane.tabs.remove(pane.active_tab);
        pane.active_tab = pane.active_tab.min(pane.tabs.len() - 1);
        let uri = pane.tab().uri.clone();
        self.navigate_pane(pane_id, uri, false, cx);
    }

    fn on_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane_state_mut(self.active_pane);
        if pane.tabs.len() > 1 {
            pane.active_tab = (pane.active_tab + 1) % pane.tabs.len();
            cx.notify();
        }
    }

    fn on_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane_state_mut(self.active_pane);
        if pane.tabs.len() > 1 {
            pane.active_tab = (pane.active_tab + pane.tabs.len() - 1) % pane.tabs.len();
            cx.notify();
        }
    }

    fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let uri = self.pane_state(pane_id).tab().uri.clone();
        self.navigate_pane(pane_id, uri, false, cx);
    }

    fn on_start_filter(&mut self, _: &StartFilter, _: &mut Window, cx: &mut Context<Self>) {
        let cur = self.active_pane_state().tab().model.filter.query.clone();
        self.input_mode = InputMode::Filter { buffer: cur };
        cx.notify();
    }

    fn on_cancel_mode(&mut self, _: &CancelMode, _: &mut Window, cx: &mut Context<Self>) {
        if self.input_mode.is_active() {
            self.input_mode = InputMode::None;
            cx.notify();
        } else if !self.active_pane_state().tab().model.filter.query.is_empty() {
            self.pane_state_mut(self.active_pane)
                .tab_mut()
                .model
                .filter
                .query
                .clear();
            self.schedule_sort(self.active_pane, None, cx);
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

    fn on_new_folder(&mut self, _: &NewFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.input_mode = InputMode::NewFolder {
            buffer: String::new(),
        };
        cx.notify();
    }

    fn on_rename_selected(&mut self, _: &RenameSelected, _: &mut Window, cx: &mut Context<Self>) {
        let entry = self.active_pane_state().tab().model.selected_entry().cloned();
        if let Some(entry) = entry {
            self.input_mode = InputMode::Rename {
                target: entry.uri,
                buffer: entry.name,
            };
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let pane_id = self.active_pane;
        let active_tab_ix = self.pane_state(pane_id).active_tab;
        let tabs: Vec<(usize, String)> = self
            .pane_state(pane_id)
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| (i, tab.title()))
            .collect();
        let show_hidden = self.pane_state(pane_id).tab().model.filter.show_hidden;

        let mut tab_strip = div().flex().items_center().gap_1().flex_1().min_w_0().overflow_hidden();
        for (ix, title) in tabs {
            let is_cur = ix == active_tab_ix;
            tab_strip = tab_strip.child(
                div()
                    .id(SharedString::from(format!("tab-{ix}")))
                    .h(px(24.0))
                    .px_2p5()
                    .rounded(px(3.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .when(is_cur, |el| {
                        el.bg(t.bg_canvas)
                            .border_color(t.border)
                            .text_color(t.text_primary)
                    })
                    .when(!is_cur, |el| {
                        el.border_color(t.bg_toolbar)
                            .text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    })
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.pane_state_mut(pane_id).active_tab = ix;
                        cx.notify();
                    }))
                    .child(title),
            );
        }

        tab_strip = tab_strip.child(toolbar_btn("btn-new-tab", "+", false, t, cx.listener(|this, _ev, _w, cx| {
            let pane_id = this.active_pane;
            let uri = this.pane_state(pane_id).tab().uri.clone();
            let pane = this.pane_state_mut(pane_id);
            pane.tabs.push(TabState::new(uri.clone()));
            pane.active_tab = pane.tabs.len() - 1;
            this.navigate_pane(pane_id, uri, false, cx);
        })));

        div()
            .h(px(TAB_BAR_HEIGHT_PX))
            .flex_shrink_0()
            .w_full()
            .px_2()
            .bg(t.bg_toolbar)
            .border_b_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .gap_1p5()
            .child(toolbar_btn(
                "btn-sidebar",
                "Sidebar",
                self.sidebar_visible,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.sidebar_visible = !this.sidebar_visible;
                    cx.notify();
                }),
            ))
            .child(toolbar_btn(
                "btn-back",
                "<",
                false,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.on_go_back(&GoBack, _w, cx);
                }),
            ))
            .child(toolbar_btn(
                "btn-fwd",
                ">",
                false,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.on_go_forward(&GoForward, _w, cx);
                }),
            ))
            .child(toolbar_btn(
                "btn-up",
                "^",
                false,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.go_parent(cx);
                }),
            ))
            .child(div().w(px(1.0)).h(px(16.0)).bg(t.border))
            .child(tab_strip)
            .child(toolbar_btn(
                "btn-hidden",
                ".*",
                show_hidden,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.on_toggle_hidden(&ToggleHidden, _w, cx);
                }),
            ))
            .child(toolbar_btn(
                "btn-split",
                "Split",
                self.split_enabled,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.on_toggle_split(&ToggleSplitPane, _w, cx);
                }),
            ))
            .child(toolbar_btn(
                "btn-refresh",
                "Reload",
                false,
                t,
                cx.listener(|this, _ev, _w, cx| {
                    this.on_refresh(&Refresh, _w, cx);
                }),
            ))
            .into_any_element()
    }
}

fn toolbar_btn(
    id: &'static str,
    label: &'static str,
    active: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(22.0))
        .px_2()
        .rounded(px(3.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_xs()
        .when(active, |el| el.bg(t.bg_selected).text_color(t.accent))
        .when(!active, |el| {
            el.text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
        })
        .on_click(on_click)
        .child(label)
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let inner_context = if self.input_mode.is_active() {
            "ScribaInput"
        } else {
            "FilePane"
        };

        let mut content = div().flex_1().min_h_0().w_full().flex().overflow_hidden();
        if self.sidebar_visible {
            content = content.child(render_sidebar(self, cx));
        }
        content = content.child(render_pane(self, PaneId::Left, cx));
        if self.split_enabled {
            content = content
                .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(t.border))
                .child(render_pane(self, PaneId::Right, cx));
        }

        div()
            .id("scriba-workspace")
            .size_full()
            .bg(t.bg_canvas)
            .text_color(t.text_primary)
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context("ScribaWorkspace")
            .on_key_down(cx.listener(Self::on_input_key_down))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_toggle_split))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_focus_path_bar))
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_toggle_hidden))
            .on_action(cx.listener(Self::on_go_back))
            .on_action(cx.listener(Self::on_go_forward))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_rename_selected))
            .on_action(cx.listener(Self::on_cancel_mode))
            .on_action(cx.listener(Self::on_sort_by_name))
            .on_action(cx.listener(Self::on_sort_by_size))
            .on_action(cx.listener(Self::on_sort_by_modified))
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .key_context(inner_context)
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::on_move_down))
                    .on_action(cx.listener(Self::on_move_up))
                    .on_action(cx.listener(Self::on_jump_top))
                    .on_action(cx.listener(Self::on_jump_bottom))
                    .on_action(cx.listener(Self::on_page_up))
                    .on_action(cx.listener(Self::on_page_down))
                    .on_action(cx.listener(Self::on_open_selected))
                    .on_action(cx.listener(Self::on_go_parent))
                    .on_action(cx.listener(Self::on_start_filter))
                    .on_action(cx.listener(Self::on_focus_next_pane))
                    .child(content),
            )
            .child(render_status_bar(self))
    }
}
