use gpui::{
    AnyElement, AppContext, Context, ExternalDragPayload, ExternalPaths, FileDragPaths,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Render,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use scriba_core::{
    CloudAccountStatus, FileKind, FileOperation, GitFileState, ScribaUri, SortDirection, SortField,
};

use crate::format::{format_modified, format_size, format_unix_mode};
use crate::icons::{
    ICON_CLOSE_SM_SVG, ICON_EXTERNAL_LINK_SVG, ICON_GDRIVE_SVG, ICON_GITHUB_SVG,
    ICON_STAR_FILLED_SVG, ICON_STAR_SVG, render_entry_icon, render_mono_svg,
};
use crate::state::{GridZoomMetrics, InputMode, PaneId, ViewMode};
use crate::theme::{HEADER_HEIGHT_PX, PATH_BAR_HEIGHT_PX, ROW_HEIGHT_PX, Theme};
use crate::views::git_panel::git_status_color;
use crate::views::workspace_view::WorkspaceView;

/// Payload carried by internal drags (into folders, sidebar, Trash, split pane)
/// and exported as `text/uri-list` via `external_drag_payload` when leaving the window.
#[derive(Clone, Debug)]
pub struct DraggedEntries {
    pub source_pane: PaneId,
    pub source_dir: ScribaUri,
    pub entries: Vec<(ScribaUri, bool)>,
    pub label: String,
}

struct DragBadgeView {
    label: String,
    count: usize,
    theme: Theme,
}

impl Render for DragBadgeView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let text = if self.count > 1 {
            format!("{} (+{} more)", self.label, self.count - 1)
        } else {
            self.label.clone()
        };
        div()
            .px_2p5()
            .py_1p5()
            .rounded(px(8.0))
            .bg(t.bg_panel)
            .border_1()
            .border_color(t.accent)
            .shadow_md()
            .text_xs()
            .text_color(t.text_primary)
            .child(text)
    }
}

/// Validates dragged source URIs against `dest_dir`, rejecting self-drops,
/// drops into a folder's own descendant, and no-op drops into the same parent.
pub fn validate_internal_drop(sources: &[(ScribaUri, bool)], dest_dir: &ScribaUri) -> Vec<ScribaUri> {
    let dest_local = dest_dir.to_local_path();
    sources
        .iter()
        .filter(|(src, is_dir)| {
            if src == dest_dir {
                return false;
            }
            if src.parent().as_ref() == Some(dest_dir) {
                return false;
            }
            if *is_dir
                && let (Some(sp), Some(dp)) = (src.to_local_path(), dest_local.as_ref())
                && dp.starts_with(&sp)
            {
                return false;
            }
            true
        })
        .map(|(src, _)| src.clone())
        .collect()
}

/// Validates externally dropped local paths against `dest_dir`, rejecting self-drops,
/// drops into a folder's own descendant, and no-op drops back into the same parent.
pub fn validate_external_drop(raw_paths: &[std::path::PathBuf], dest_dir: &ScribaUri) -> Vec<ScribaUri> {
    let dest_local = dest_dir.to_local_path();
    raw_paths
        .iter()
        .filter(|src| {
            let Some(dp) = dest_local.as_ref() else {
                return true;
            };
            if src.as_path() == dp.as_path() {
                return false;
            }
            if dp.starts_with(src.as_path()) {
                return false;
            }
            if src.parent() == Some(dp.as_path()) {
                return false;
            }
            true
        })
        .map(|p| ScribaUri::from_local_path(p))
        .collect()
}

fn build_drag_payload(
    this: &WorkspaceView,
    pane_id: PaneId,
    row_ix: usize,
    entry: &scriba_core::VfsEntry,
) -> DraggedEntries {
    let tab = this.pane_state(pane_id).tab();
    let entries = if tab.model.is_selected(row_ix) && tab.model.selected_rows.len() > 1 {
        let mut selected: Vec<(ScribaUri, bool)> = Vec::new();
        for &ix in &tab.model.selected_rows {
            if let Some(e) = tab.model.entry_at(ix) {
                selected.push((e.uri.clone(), e.is_dir_like()));
            }
        }
        selected
    } else {
        vec![(entry.uri.clone(), entry.is_dir_like())]
    };
    DraggedEntries {
        source_pane: pane_id,
        source_dir: tab.uri.clone(),
        entries,
        label: entry.name.clone(),
    }
}

/// Renders one browser pane: path/breadcrumb bar, sortable column headers,
/// external drop target, and virtualized List or Grid view.
pub fn render_pane(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let is_active = view.active_pane == pane_id;
    let pane = view.pane_state(pane_id);
    let tab = pane.tab();
    let visible_len = tab.model.visible_indices.len();
    let sort = tab.model.sort;
    let view_mode = tab.view_mode;
    let scroll_handle = tab.scroll_handle.clone();
    let show_split_accent = view.split_enabled;
    let is_trash = tab.uri.scheme() == "trash";
    let is_github = tab.uri.scheme() == "github";
    let is_github_root = is_github && tab.uri.display_path().trim_end_matches('/') == "github:/";
    let is_gdrive = tab.uri.scheme() == "gdrive";

    let path_bar = view
        .split_enabled
        .then(|| render_path_bar(view, pane_id, cx));

    let header = div()
        .h(px(HEADER_HEIGHT_PX))
        .flex_shrink_0()
        .w_full()
        .bg(t.bg_panel)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .px_2()
        .text_xs()
        .text_color(t.text_muted)
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(header_cell(
            pane_id,
            "hdr-name",
            "Name",
            SortField::Name,
            sort.field,
            sort.direction,
            true,
            None,
            t,
            cx,
        ))
        .child(header_cell(
            pane_id,
            "hdr-size",
            "Size",
            SortField::Size,
            sort.field,
            sort.direction,
            false,
            Some(82.0),
            t,
            cx,
        ))
        .child(header_cell(
            pane_id,
            "hdr-mod",
            if is_trash { "Deleted" } else { "Modified" },
            SortField::Modified,
            sort.field,
            sort.direction,
            false,
            Some(132.0),
            t,
            cx,
        ))
        .child(
            div()
                .w(px(90.0))
                .flex_shrink_0()
                .text_right()
                .font_family(mono)
                .child("Mode"),
        );

    let list_body: AnyElement = if is_gdrive && view.gdrive_status == CloudAccountStatus::SignedOut {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(render_mono_svg(ICON_GDRIVE_SVG, 42.0, t.text_muted))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child("Google Drive"),
            )
            .child(
                div()
                    .max_w(px(360.0))
                    .text_center()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child("Browse, preview, upload, and manage your Google Drive files directly inside Scriba."),
            )
            .child(
                div()
                    .id("gdrive-empty-signin")
                    .mt_1()
                    .px_4()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(t.accent)
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.on_accent)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_gdrive_login_modal(cx);
                    }))
                    .child("Sign in to Google Drive"),
            )
            .into_any_element()
    } else if is_github
        && is_github_root
        && view.github_status == CloudAccountStatus::SignedOut
    {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(render_mono_svg(ICON_GITHUB_SVG, 42.0, t.text_muted))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child("Browse your GitHub repositories"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child("Sign in to browse repositories, preview code, and clone locally."),
            )
            .child(
                div()
                    .id("github-empty-signin")
                    .mt_1()
                    .h(px(32.0))
                    .px_4()
                    .rounded(px(6.0))
                    .bg(t.accent)
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.on_accent)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_github_login_modal(cx);
                    }))
                    .child("Sign in to GitHub"),
            )
            .into_any_element()
    } else if let Some(err) = &tab.model.error {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px_4()
            .text_xs()
            .text_color(t.danger)
            .child(err.clone())
            .into_any_element()
    } else if view_mode == ViewMode::Graph {
        crate::views::graph_view::render_graph(view, pane_id, cx)
    } else if visible_len == 0 && !tab.model.loading {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(t.text_muted)
            .child(if tab.model.searching {
                "Searching subfolders…"
            } else if !tab.model.filter.query.is_empty() {
                "No results found"
            } else if is_trash {
                "Trash is empty"
            } else {
                "Empty directory"
            })
            .into_any_element()
    } else {
        match view_mode {
            ViewMode::Grid => render_grid(
                pane_id,
                visible_len,
                view.grid_columns(),
                view.grid_zoom(),
                scroll_handle.clone(),
                cx,
            ),
            ViewMode::List => render_list(pane_id, visible_len, scroll_handle.clone(), cx),
            ViewMode::Graph => unreachable!(),
        }
    };

    let trash_bar = if is_trash {
        Some(render_trash_bar(view, pane_id, cx))
    } else if is_github {
        Some(render_github_bar(view, pane_id, cx))
    } else if is_gdrive {
        Some(render_gdrive_bar(view, pane_id, cx))
    } else {
        None
    };

    let marquee_overlay = view
        .marquee
        .as_ref()
        .filter(|m| m.pane_id == pane_id && m.active)
        .and_then(|m| {
            let state = scroll_handle.0.borrow();
            let bounds = state.base_handle.bounds();
            let vw = f32::from(bounds.size.width);
            let vh = f32::from(bounds.size.height);
            if vw <= 0.0 || vh <= 0.0 {
                return None;
            }
            let scroll_y = (-f32::from(state.base_handle.offset().y)).max(0.0);
            let x0 = m.anchor_content.0.min(m.current_content.0).clamp(0.0, vw);
            let x1 = m.anchor_content.0.max(m.current_content.0).clamp(0.0, vw);
            let y0 = (m.anchor_content.1.min(m.current_content.1) - scroll_y).clamp(0.0, vh);
            let y1 = (m.anchor_content.1.max(m.current_content.1) - scroll_y).clamp(0.0, vh);
            let w = x1 - x0;
            let h = y1 - y0;
            if w < 1.0 && h < 1.0 {
                return None;
            }
            let mut fill = t.accent;
            fill.a = if t.is_dark { 0.16 } else { 0.14 };
            let mut border = t.accent;
            border.a = 0.72;
            Some(
                div()
                    .absolute()
                    .left(px(x0))
                    .top(px(y0))
                    .w(px(w.max(2.0)))
                    .h(px(h.max(2.0)))
                    .rounded(px(3.0))
                    .bg(fill)
                    .border_1()
                    .border_color(border)
                    .into_any_element(),
            )
        });

    div()
        .id(pane_id.element_key())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .bg(t.bg_canvas)
        .flex()
        .flex_col()
        .when(show_split_accent, |el| {
            el.border_t_2()
                .border_color(if is_active { t.border_focused } else { t.border })
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                if std::mem::take(&mut this.suppress_next_pane_mouse_down) {
                    return;
                }
                window.focus(&this.focus_handle, cx);
                let cleared = this.dismiss_transient_inputs();
                let pane_changed = this.active_pane != pane_id;
                if pane_changed {
                    this.active_pane = pane_id;
                    this.refresh_preview(cx);
                }
                let additive = ev.modifiers.control || ev.modifiers.shift;
                let deselected = if !additive
                    && this.pane_state(pane_id).tab().model.has_selection()
                {
                    this.pane_state_mut(pane_id)
                        .tab_mut()
                        .model
                        .clear_selection();
                    this.refresh_preview(cx);
                    true
                } else {
                    false
                };
                if this.pane_state(pane_id).tab().view_mode != ViewMode::Graph {
                    this.begin_marquee(pane_id, ev.position, additive);
                }
                if cleared || pane_changed || deselected {
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.open_background_context_menu(pane_id, ev.position, cx);
            }),
        )
        .drag_over::<ExternalPaths>({
            let hl = t.border_focused;
            move |style, _paths, _window, _cx| style.border_1().border_color(hl)
        })
        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _window, cx| {
            let dest = this.pane_state(pane_id).tab().uri.clone();
            this.handle_external_drop(paths, dest, cx);
        }))
        .on_drop(cx.listener(move |this, drag: &DraggedEntries, window, cx| {
            let dest = this.pane_state(pane_id).tab().uri.clone();
            if dest != drag.source_dir {
                this.handle_internal_drop(
                    drag,
                    dest,
                    window.modifiers().control,
                    window.modifiers().shift,
                    cx,
                );
            }
        }))
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _window, cx| {
            if ev.modifiers.control && this.pane_state(pane_id).tab().view_mode == ViewMode::Grid {
                let delta_y = match ev.delta {
                    ScrollDelta::Lines(p) => p.y,
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                };
                if delta_y > 0.0 {
                    this.adjust_grid_zoom(1, cx);
                } else if delta_y < 0.0 {
                    this.adjust_grid_zoom(-1, cx);
                }
                cx.stop_propagation();
            }
        }))
        .when_some(path_bar, |el, bar| el.child(bar))
        .when_some(trash_bar, |el, bar| el.child(bar))
        .when(view_mode == ViewMode::List, |el| el.child(header))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(list_body)
                .when(tab.model.searching, |el| {
                    el.child(
                        div()
                            .id("pane-searching-pill")
                            .absolute()
                            .right(px(14.0))
                            .bottom(px(12.0))
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(t.bg_panel)
                            .border_1()
                            .border_color(t.border)
                            .shadow_md()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(t.text_secondary)
                            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                                cx.stop_propagation();
                            })
                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(t.accent))
                            .child("Searching…")
                            .child(
                                div()
                                    .id("pane-searching-stop")
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _ev, _w, cx| {
                                            this.stop_recursive_search(pane_id, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(render_mono_svg(ICON_CLOSE_SM_SVG, 11.0, t.text_muted)),
                            ),
                    )
                })
                .when_some(marquee_overlay, |el, ov| el.child(ov)),
        )
        .into_any_element()
}

/// Computes indices of Grid or List entries intersecting a content-space marquee rect.
pub fn compute_marquee_hits(
    rect: (f32, f32, f32, f32),
    view_mode: ViewMode,
    visible_len: usize,
    viewport_w: f32,
    cols: usize,
    row_h: f32,
) -> Vec<usize> {
    if visible_len == 0 {
        return Vec::new();
    }
    let (rx0, ry0, rx1, ry1) = rect;
    let x0 = rx0.min(rx1);
    let x1 = rx0.max(rx1);
    let y0 = ry0.min(ry1);
    let y1 = ry0.max(ry1);
    if y1 < 0.0 {
        return Vec::new();
    }

    let mut hits = Vec::new();
    match view_mode {
        ViewMode::List => {
            let r_start = (y0.max(0.0) / ROW_HEIGHT_PX).floor() as usize;
            let r_end = (y1.max(0.0) / ROW_HEIGHT_PX).floor() as usize;
            if r_start < visible_len {
                let last = r_end.min(visible_len - 1);
                hits.extend(r_start..=last);
            }
        }
        ViewMode::Grid => {
            let cols = cols.max(1);
            let row_h = row_h.max(1.0);
            let pad_x = 12.0;
            let gap = 8.0;
            let pad_y = 4.0;
            let tile_h = (row_h - 10.0).max(1.0);
            let col_w =
                ((viewport_w - 2.0 * pad_x - (cols.saturating_sub(1) as f32) * gap) / cols as f32)
                    .max(1.0);
            let row_count = visible_len.div_ceil(cols);
            let r_start = (y0.max(0.0) / row_h).floor() as usize;
            let r_end = (y1.max(0.0) / row_h).floor() as usize;
            if r_start < row_count {
                let last_row = r_end.min(row_count - 1);
                for r in r_start..=last_row {
                    let tile_y0 = r as f32 * row_h + pad_y;
                    let tile_y1 = tile_y0 + tile_h;
                    if tile_y1 < y0 || tile_y0 > y1 {
                        continue;
                    }
                    for c in 0..cols {
                        let idx = r * cols + c;
                        if idx >= visible_len {
                            break;
                        }
                        let tile_x0 = pad_x + c as f32 * (col_w + gap);
                        let tile_x1 = tile_x0 + col_w;
                        if tile_x1 >= x0 && tile_x0 <= x1 {
                            hits.push(idx);
                        }
                    }
                }
            }
        }
        ViewMode::Graph => {}
    }
    hits
}

fn render_list(
    pane_id: PaneId,
    visible_len: usize,
    scroll_handle: gpui::UniformListScrollHandle,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let list_id = SharedString::from(format!("{}-list", pane_id.element_key()));
    uniform_list(
        list_id,
        visible_len,
        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
            let t = this.theme;
            let mono = this.services.mono_font.clone();
            let pane_is_active = this.active_pane == pane_id;
            let model = &this.pane_state(pane_id).tab().model;
            let mut rows = Vec::with_capacity(range.len());

            for row_ix in range {
                let Some(entry) = model.entry_at(row_ix) else {
                    continue;
                };
                let is_selected = model.is_selected(row_ix);
                let is_cut = this.cut_uris.contains(&entry.uri);
                let is_dir = entry.is_dir_like();
                let git_status = this.git_snapshot.as_ref().and_then(|snap| {
                    entry
                        .uri
                        .to_local_path()
                        .and_then(|p| snap.entry_status(&p, is_dir))
                });
                let is_git_ignored = git_status == Some(GitFileState::Ignored);

                let name_color = match git_status {
                    Some(st) if st != GitFileState::Ignored => git_status_color(st, t),
                    Some(GitFileState::Ignored) => t.text_muted,
                    _ => match entry.kind {
                        FileKind::Directory | FileKind::MountPoint => t.text_primary,
                        FileKind::Symlink { broken: true, .. } => t.danger,
                        FileKind::Symlink { .. } => t.accent_symlink,
                        _ if entry.unix_mode.is_some_and(|m| m & 0o111 != 0) => t.accent_exec,
                        _ if entry.is_hidden || is_cut => t.text_secondary,
                        _ => t.text_primary,
                    },
                };

                let icon_path = if is_dir {
                    None
                } else {
                    this.services
                        .interop
                        .resolve_file_icon_path(&entry.name, entry.mime_type.as_deref())
                };
                let thumb_path = if is_dir {
                    None
                } else {
                    this.thumbnail_cache.get(&entry.uri).cloned()
                };
                let icon_el = render_entry_icon(entry, thumb_path, icon_path, false, (18.0, 18.0), 18.0, t);

                let display_name = match &entry.symlink_target {
                    Some(target) => format!("{} -> {target}", entry.name),
                    None => entry.name.clone(),
                };

                let size_str = format_size(entry.size, is_dir);
                let mod_str = format_modified(entry.modified);
                let mode_str = format_unix_mode(entry.unix_mode);
                let is_picker = this.file_chooser.is_some();
                let entry_uri = entry.uri.clone();
                let drop_dir_uri = entry.uri.clone();
                let drop_dir_uri_ext = entry.uri.clone();
                let interop_drag = this.services.interop.clone();
                let drag_payload = build_drag_payload(this, pane_id, row_ix, entry);
                let drag_badge_label = drag_payload.label.clone();
                let drag_badge_count = drag_payload.entries.len();

                rows.push(
                    div()
                        .id(row_ix)
                        .h(px(ROW_HEIGHT_PX))
                        .w_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .when(is_cut, |el| el.opacity(0.55))
                        .when(!is_cut && is_git_ignored, |el| el.opacity(0.50))
                        .when(is_selected && pane_is_active, |el| el.bg(t.bg_selected))
                        .when(is_selected && !pane_is_active, |el| {
                            el.bg(t.bg_selected_inactive)
                        })
                        .when(!is_selected, |el| el.hover(|s| s.bg(t.bg_hover)))
                        .on_drag(drag_payload, move |_d, _offset, _w, cx| {
                            cx.new(|_| DragBadgeView {
                                label: drag_badge_label.clone(),
                                count: drag_badge_count,
                                theme: t,
                            })
                        })
                        .external_drag_payload::<DraggedEntries>(move |drag, _w, _cx| {
                            if is_picker {
                                return None;
                            }
                            let paths: Vec<(std::path::PathBuf, bool)> = drag
                                .entries
                                .iter()
                                .filter_map(|(u, is_d)| {
                                    u.to_local_path()
                                        .or_else(|| interop_drag.resolve_fuse_path(u))
                                        .map(|p| (p, *is_d))
                                })
                                .collect();
                            (!paths.is_empty())
                                .then(|| ExternalDragPayload::Files(FileDragPaths::new(paths)))
                        })
                        .when(is_dir, |el| {
                            let hl = t.border_focused;
                            let bg_hl = t.bg_selected;
                            el.drag_over::<DraggedEntries>(move |style, _drag, _w, _cx| {
                                style.bg(bg_hl).border_color(hl)
                            })
                            .drag_over::<ExternalPaths>(move |style, _paths, _w, _cx| {
                                style.bg(bg_hl).border_color(hl)
                            })
                            .on_drop(cx.listener(move |this, drag: &DraggedEntries, window, cx| {
                                this.handle_internal_drop(
                                    drag,
                                    drop_dir_uri.clone(),
                                    window.modifiers().control,
                                    window.modifiers().shift,
                                    cx,
                                );
                            }))
                            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _w, cx| {
                                this.handle_external_drop(paths, drop_dir_uri_ext.clone(), cx);
                            }))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                this.suppress_next_pane_mouse_down = true;
                                window.focus(&this.focus_handle, cx);
                                this.dismiss_transient_inputs();
                                this.active_pane = pane_id;
                                {
                                    let model = &mut this.pane_state_mut(pane_id).tab_mut().model;
                                    if ev.modifiers.shift {
                                        model.select_range_to(row_ix);
                                    } else if ev.modifiers.control {
                                        model.toggle_row(row_ix);
                                    } else if !model.is_selected(row_ix) {
                                        model.select_single(row_ix);
                                    }
                                }
                                if ev.click_count >= 2 {
                                    if is_dir {
                                        this.navigate_pane(pane_id, entry_uri.clone(), true, cx);
                                    } else if this.file_chooser.is_some() {
                                        this.on_file_chooser_entry_activate(entry_uri.clone(), cx);
                                        this.confirm_file_chooser(window, cx);
                                    } else {
                                        this.open_selected(cx);
                                    }
                                } else {
                                    if !is_dir && this.file_chooser.is_some() {
                                        this.on_file_chooser_entry_activate(entry_uri.clone(), cx);
                                    }
                                    this.refresh_preview(cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                this.open_item_context_menu(pane_id, row_ix, ev.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pr_2()
                                .child(
                                    div()
                                        .w(px(20.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon_el),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(name_color)
                                        .child(display_name),
                                )
                                .when_some(
                                    git_status.filter(|s| *s != GitFileState::Ignored),
                                    |el, st| {
                                        let badge_color = git_status_color(st, t);
                                        if is_dir {
                                            el.child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .flex_shrink_0()
                                                    .rounded(px(999.0))
                                                    .bg(badge_color),
                                            )
                                        } else {
                                            el.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_family(mono.clone())
                                                    .text_size(px(10.5))
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(badge_color)
                                                    .child(st.badge()),
                                            )
                                        }
                                    },
                                ),
                        )
                        .child(
                            div()
                                .w(px(82.0))
                                .flex_shrink_0()
                                .text_right()
                                .font_family(mono.clone())
                                .text_color(t.text_secondary)
                                .child(size_str),
                        )
                        .child(
                            div()
                                .w(px(132.0))
                                .flex_shrink_0()
                                .text_right()
                                .font_family(mono.clone())
                                .text_color(t.text_secondary)
                                .child(mod_str),
                        )
                        .child(
                            div()
                                .w(px(90.0))
                                .flex_shrink_0()
                                .text_right()
                                .font_family(mono.clone())
                                .text_color(t.text_muted)
                                .child(mode_str),
                        ),
                );
            }

            rows
        }),
    )
    .track_scroll(&scroll_handle)
    .size_full()
    .into_any_element()
}

fn render_grid(
    pane_id: PaneId,
    visible_len: usize,
    columns: usize,
    zoom: GridZoomMetrics,
    scroll_handle: gpui::UniformListScrollHandle,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let cols = columns.max(1);
    let row_count = visible_len.div_ceil(cols);
    let list_id = SharedString::from(format!("{}-grid", pane_id.element_key()));

    uniform_list(
        list_id,
        row_count,
        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
            let t = this.theme;
            let pane_is_active = this.active_pane == pane_id;
            let mut rows = Vec::with_capacity(range.len());

            for grid_row in range {
                let start = grid_row * cols;
                let end = (start + cols).min(visible_len);
                let mut tiles: Vec<AnyElement> = Vec::with_capacity(cols);

                for row_ix in start..end {
                    let Some(entry) = this.pane_state(pane_id).tab().model.entry_at(row_ix).cloned()
                    else {
                        continue;
                    };
                    let is_selected = this.pane_state(pane_id).tab().model.is_selected(row_ix);
                    let is_cut = this.cut_uris.contains(&entry.uri);
                    let is_dir = entry.is_dir_like();
                    let git_status = this.git_snapshot.as_ref().and_then(|snap| {
                        entry
                            .uri
                            .to_local_path()
                            .and_then(|p| snap.entry_status(&p, is_dir))
                    });
                    let is_git_ignored = git_status == Some(GitFileState::Ignored);
                    let tile_name_color = match git_status {
                        Some(GitFileState::Ignored) => t.text_muted,
                        Some(st) => git_status_color(st, t),
                        None => t.text_primary,
                    };
                    let thumb_path = if is_dir {
                        None
                    } else {
                        this.thumbnail_cache.get(&entry.uri).cloned()
                    };
                    if thumb_path.is_none() && !is_dir && entry.uri.is_local_file() {
                        this.ensure_thumbnail(&entry, cx);
                    }
                    let icon_path = if is_dir || thumb_path.is_some() {
                        None
                    } else {
                        this.services
                            .interop
                            .resolve_file_icon_path(&entry.name, entry.mime_type.as_deref())
                    };

                    let preview_el = render_entry_icon(
                        &entry,
                        thumb_path,
                        icon_path,
                        true,
                        (zoom.box_w, zoom.box_h),
                        zoom.icon_px,
                        t,
                    );
                    let is_picker = this.file_chooser.is_some();
                    let entry_uri = entry.uri.clone();
                    let drop_dir_uri = entry.uri.clone();
                    let drop_dir_uri_ext = entry.uri.clone();
                    let interop_drag = this.services.interop.clone();
                    let drag_payload = build_drag_payload(this, pane_id, row_ix, &entry);
                    let drag_badge_label = drag_payload.label.clone();
                    let drag_badge_count = drag_payload.entries.len();
                    tiles.push(
                        div()
                            .id(SharedString::from(format!("tile-{row_ix}")))
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .h(px(zoom.row_h - 10.0))
                            .px_2()
                            .pt_2()
                            .pb_1p5()
                            .rounded(px(8.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_start()
                            .gap_2()
                            .cursor_pointer()
                            .border_1()
                            .when(is_cut, |el| el.opacity(0.55))
                            .when(!is_cut && is_git_ignored, |el| el.opacity(0.48))
                            .when(is_selected && pane_is_active, |el| {
                                el.bg(t.bg_selected).border_color(t.border_focused)
                            })
                            .when(is_selected && !pane_is_active, |el| {
                                el.bg(t.bg_selected_inactive).border_color(t.border)
                            })
                            .when(!is_selected, |el| {
                                el.border_color(t.bg_canvas)
                                    .hover(|s| s.bg(t.bg_hover).border_color(t.border))
                            })
                            .on_drag(drag_payload, move |_d, _offset, _w, cx| {
                                cx.new(|_| DragBadgeView {
                                    label: drag_badge_label.clone(),
                                    count: drag_badge_count,
                                    theme: t,
                                })
                            })
                            .external_drag_payload::<DraggedEntries>(move |drag, _w, _cx| {
                                if is_picker {
                                    return None;
                                }
                                let paths: Vec<(std::path::PathBuf, bool)> = drag
                                    .entries
                                    .iter()
                                    .filter_map(|(u, is_d)| {
                                        u.to_local_path()
                                            .or_else(|| interop_drag.resolve_fuse_path(u))
                                            .map(|p| (p, *is_d))
                                    })
                                    .collect();
                                (!paths.is_empty())
                                    .then(|| ExternalDragPayload::Files(FileDragPaths::new(paths)))
                            })
                            .when(is_dir, |el| {
                                let hl = t.border_focused;
                                let bg_hl = t.bg_selected;
                                el.drag_over::<DraggedEntries>(move |style, _drag, _w, _cx| {
                                    style.bg(bg_hl).border_color(hl)
                                })
                                .drag_over::<ExternalPaths>(move |style, _paths, _w, _cx| {
                                    style.bg(bg_hl).border_color(hl)
                                })
                                .on_drop(cx.listener(
                                    move |this, drag: &DraggedEntries, window, cx| {
                                        this.handle_internal_drop(
                                            drag,
                                            drop_dir_uri.clone(),
                                            window.modifiers().control,
                                            window.modifiers().shift,
                                            cx,
                                        );
                                    },
                                ))
                                .on_drop(cx.listener(
                                    move |this, paths: &ExternalPaths, _w, cx| {
                                        this.handle_external_drop(
                                            paths,
                                            drop_dir_uri_ext.clone(),
                                            cx,
                                        );
                                    },
                                ))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.suppress_next_pane_mouse_down = true;
                                    window.focus(&this.focus_handle, cx);
                                    this.dismiss_transient_inputs();
                                    this.active_pane = pane_id;
                                    {
                                        let model =
                                            &mut this.pane_state_mut(pane_id).tab_mut().model;
                                        if ev.modifiers.shift {
                                            model.select_range_to(row_ix);
                                        } else if ev.modifiers.control {
                                            model.toggle_row(row_ix);
                                        } else if !model.is_selected(row_ix) {
                                            model.select_single(row_ix);
                                        }
                                    }
                                    if ev.click_count >= 2 {
                                        if is_dir {
                                            this.navigate_pane(pane_id, entry_uri.clone(), true, cx);
                                        } else if this.file_chooser.is_some() {
                                            this.on_file_chooser_entry_activate(entry_uri.clone(), cx);
                                            this.confirm_file_chooser(window, cx);
                                        } else {
                                            this.open_selected(cx);
                                        }
                                    } else {
                                        if !is_dir && this.file_chooser.is_some() {
                                            this.on_file_chooser_entry_activate(entry_uri.clone(), cx);
                                        }
                                        this.refresh_preview(cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.open_item_context_menu(pane_id, row_ix, ev.position, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w(px(zoom.box_w + 2.0))
                                    .h(px(zoom.box_h + 2.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(preview_el)
                                    .when_some(
                                        git_status.filter(|s| *s != GitFileState::Ignored),
                                        |el, st| {
                                            let c = git_status_color(st, t);
                                            if is_dir {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .top(px(2.0))
                                                        .right(px(2.0))
                                                        .w(px(8.0))
                                                        .h(px(8.0))
                                                        .rounded(px(999.0))
                                                        .bg(c)
                                                        .border_1()
                                                        .border_color(t.bg_canvas),
                                                )
                                            } else {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .top(px(0.0))
                                                        .right(px(-4.0))
                                                        .px_1()
                                                        .rounded(px(3.0))
                                                        .bg(t.bg_panel)
                                                        .border_1()
                                                        .border_color(c)
                                                        .text_size(px(9.0))
                                                        .font_weight(gpui::FontWeight::BOLD)
                                                        .text_color(c)
                                                        .child(st.badge()),
                                                )
                                            }
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .max_h(px(48.0))
                                    .overflow_hidden()
                                    .text_center()
                                    .text_xs()
                                    .line_height(px(15.0))
                                    .line_clamp(3)
                                    .text_color(tile_name_color)
                                    .child(entry.name),
                            )
                            .into_any_element(),
                    );
                }

                // True CSS Grid with equal `minmax(0, 1fr)` tracks locks every column
                // to the exact same pixel line regardless of filename length or row fill.
                rows.push(
                    div()
                        .id(SharedString::from(format!("grow-{grid_row}")))
                        .h(px(zoom.row_h))
                        .w_full()
                        .px_3()
                        .py_1()
                        .grid()
                        .grid_cols(cols as u16)
                        .gap_2()
                        .children(tiles),
                );
            }

            rows
        }),
    )
    .track_scroll(&scroll_handle)
    .size_full()
    .into_any_element()
}

fn render_trash_bar(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    div()
        .h(px(28.0))
        .flex_shrink_0()
        .w_full()
        .px_2()
        .bg(t.bg_input)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(div().text_color(t.text_secondary).child("Trash"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("btn-restore-trash")
                        .px_2()
                        .py_0p5()
                        .rounded(px(3.0))
                        .bg(t.bg_selected)
                        .text_color(t.accent)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, _w, cx| {
                            let uris = this.pane_state(pane_id).tab().model.selected_uris();
                            if !uris.is_empty() {
                                this.services
                                    .ops
                                    .enqueue(FileOperation::RestoreFromTrash { targets: uris });
                                this.refresh_pane(pane_id, cx);
                            }
                        }))
                        .child("Restore Selected"),
                )
                .child(
                    div()
                        .id("btn-empty-trash")
                        .px_2()
                        .py_0p5()
                        .rounded(px(3.0))
                        .bg(t.bg_badge)
                        .text_color(t.danger)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, _w, cx| {
                            this.services.ops.enqueue(FileOperation::EmptyTrash);
                            this.refresh_pane(pane_id, cx);
                        }))
                        .child("Empty Trash"),
                ),
        )
        .into_any_element()
}

fn render_github_bar(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let uri = view.pane_state(pane_id).tab().uri.clone();
    let segs: Vec<&str> = uri
        .as_str()
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let is_repo_view = segs.len() >= 2;
    let has_selected_repo = !is_repo_view
        && view
            .pane_state(pane_id)
            .tab()
            .model
            .selected_entry()
            .is_some();
    let signed_in_user = view.github_status.username().map(ToOwned::to_owned);

    let left_info = if is_repo_view {
        let fallback_name = format!("{}/{}", segs[0], segs[1]);
        let repo_meta = view.github_active_repo.as_ref();
        let title = repo_meta
            .map(|r| r.full_name.clone())
            .unwrap_or(fallback_name);
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(render_mono_svg(ICON_GITHUB_SVG, 13.0, t.text_primary))
            .child(
                div()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(title),
            )
            .when_some(repo_meta, |el, meta| {
                el.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.0))
                        .bg(t.bg_badge)
                        .text_size(px(10.0))
                        .text_color(t.text_secondary)
                        .child(if meta.is_private { "Private" } else { "Public" }),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.0))
                        .bg(t.bg_badge)
                        .text_size(px(10.0))
                        .text_color(t.text_muted)
                        .child(meta.default_branch.clone()),
                )
                .when(meta.stars > 0, |el| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(format!("★ {}", meta.stars)),
                    )
                })
            })
            .into_any_element()
    } else {
        let label = match signed_in_user {
            Some(ref u) => format!("GitHub · @{u}"),
            None => "GitHub · Not signed in".into(),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(render_mono_svg(ICON_GITHUB_SVG, 13.0, t.text_primary))
            .child(div().text_color(t.text_secondary).child(label))
            .into_any_element()
    };

    let mut right_actions = div().flex().items_center().gap_1p5().flex_shrink_0();
    if is_repo_view {
        right_actions = right_actions
            .child(
                div()
                    .id("gh-bar-clone")
                    .px_2p5()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(t.accent)
                    .text_color(t.on_accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_github_clone_modal(cx);
                    }))
                    .child("Clone…"),
            )
            .child(
                div()
                    .id("gh-bar-open-web")
                    .px_2()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(t.bg_badge)
                    .text_color(t.text_primary)
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg_selected))
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_github_in_browser(cx);
                    }))
                    .child(render_mono_svg(
                        ICON_EXTERNAL_LINK_SVG,
                        11.0,
                        t.text_secondary,
                    ))
                    .child("Open on GitHub"),
            );
    } else {
        if has_selected_repo {
            right_actions = right_actions.child(
                div()
                    .id("gh-bar-clone-sel")
                    .px_2p5()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(t.accent)
                    .text_color(t.on_accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_github_clone_selected(cx);
                    }))
                    .child("Clone Selected…"),
            );
        }
        right_actions = right_actions.child(
            div()
                .id("gh-bar-refresh")
                .px_2()
                .py_0p5()
                .rounded(px(4.0))
                .bg(t.bg_badge)
                .text_color(t.text_primary)
                .cursor_pointer()
                .hover(|s| s.bg(t.bg_selected))
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.refresh_pane(pane_id, cx);
                }))
                .child("Refresh"),
        );
        if view.github_status.is_signed_in() {
            right_actions = right_actions.child(
                div()
                    .id("gh-bar-signout")
                    .px_2()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(t.bg_badge)
                    .text_color(t.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg_selected).text_color(t.text_primary))
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.github_sign_out(cx);
                    }))
                    .child("Sign Out"),
            );
        } else {
            right_actions = right_actions.child(
                div()
                    .id("gh-bar-signin")
                    .px_2p5()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(t.accent)
                    .text_color(t.on_accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        this.open_github_login_modal(cx);
                    }))
                    .child("Sign In…"),
            );
        }
    }

    div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .px_2p5()
        .bg(t.bg_input)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(left_info)
        .child(right_actions)
        .into_any_element()
}

fn render_gdrive_bar(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let active_uri = view.pane_state(pane_id).tab().uri.clone();
    let active_str = active_uri.as_str();
    let in_shared = active_str.starts_with("gdrive://shared");
    let in_starred = active_str.starts_with("gdrive://starred");
    let in_my_drive = !in_shared && !in_starred;

    let section_pill = |id: &'static str,
                        label: &'static str,
                        target: &'static str,
                        active: bool,
                        cx: &mut Context<WorkspaceView>| {
        div()
            .id(id)
            .px_2()
            .py_0p5()
            .rounded(px(4.0))
            .bg(if active { t.bg_selected } else { t.bg_input })
            .text_color(if active { t.accent } else { t.text_secondary })
            .font_weight(if active {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::NORMAL
            })
            .cursor_pointer()
            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
            .on_click(cx.listener(move |this, _ev, _w, cx| {
                if let Ok(uri) = ScribaUri::parse(target) {
                    this.navigate_pane(pane_id, uri, true, cx);
                }
            }))
            .child(label)
    };

    let left = div()
        .flex()
        .items_center()
        .gap_1p5()
        .min_w_0()
        .child(render_mono_svg(ICON_GDRIVE_SVG, 13.0, t.text_primary))
        .child(section_pill(
            "gd-sec-mydrive",
            "My Drive",
            "gdrive://my-drive",
            in_my_drive,
            cx,
        ))
        .child(section_pill(
            "gd-sec-shared",
            "Shared with me",
            "gdrive://shared",
            in_shared,
            cx,
        ))
        .child(section_pill(
            "gd-sec-starred",
            "Starred",
            "gdrive://starred",
            in_starred,
            cx,
        ));

    let quota_badge = view.gdrive_quota.as_ref().map(|q| {
        let used = format_size(q.usage_bytes, false);
        let text = match q.limit_bytes {
            Some(lim) if lim > 0 => format!("{used} / {}", format_size(lim, false)),
            _ => used,
        };
        div()
            .px_1p5()
            .py_0p5()
            .rounded(px(4.0))
            .bg(t.bg_badge)
            .text_size(px(10.0))
            .text_color(t.text_muted)
            .child(text)
    });

    let mut right = div().flex().items_center().gap_1p5().flex_shrink_0();
    if let Some(badge) = quota_badge {
        right = right.child(badge);
    }
    right = right
        .child(
            div()
                .id("gd-bar-open-web")
                .px_2()
                .py_0p5()
                .rounded(px(4.0))
                .bg(t.bg_badge)
                .text_color(t.text_primary)
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.bg(t.bg_selected))
                .on_click(cx.listener(|this, _ev, _w, cx| {
                    this.open_gdrive_in_browser(cx);
                }))
                .child(render_mono_svg(
                    ICON_EXTERNAL_LINK_SVG,
                    11.0,
                    t.text_secondary,
                ))
                .child("Open in Drive"),
        )
        .child(
            div()
                .id("gd-bar-refresh")
                .px_2()
                .py_0p5()
                .rounded(px(4.0))
                .bg(t.bg_badge)
                .text_color(t.text_primary)
                .cursor_pointer()
                .hover(|s| s.bg(t.bg_selected))
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.refresh_pane(pane_id, cx);
                    this.refresh_gdrive_quota(cx);
                }))
                .child("Refresh"),
        );

    if view.gdrive_status.is_signed_in() {
        right = right.child(
            div()
                .id("gd-bar-signout")
                .px_2()
                .py_0p5()
                .rounded(px(4.0))
                .bg(t.bg_badge)
                .text_color(t.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(t.bg_selected).text_color(t.text_primary))
                .on_click(cx.listener(|this, _ev, _w, cx| {
                    this.gdrive_sign_out(cx);
                }))
                .child("Sign Out"),
        );
    } else {
        right = right.child(
            div()
                .id("gd-bar-signin")
                .px_2p5()
                .py_0p5()
                .rounded(px(4.0))
                .bg(t.accent)
                .text_color(t.on_accent)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .on_click(cx.listener(|this, _ev, _w, cx| {
                    this.open_gdrive_login_modal(cx);
                }))
                .child("Sign In…"),
        );
    }

    div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .px_2p5()
        .bg(t.bg_input)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(left)
        .child(right)
        .into_any_element()
}

fn render_path_bar(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let uri = &view.pane_state(pane_id).tab().uri;
    let is_active = view.active_pane == pane_id;
    let crumbs = uri.breadcrumbs();
    let last_ix = crumbs.len().saturating_sub(1);
    let is_bookmarked = view.bookmarks.iter().any(|b| b.uri == *uri);

    let mut row = div()
        .id(SharedString::from(format!("{}-path", pane_id.element_key())))
        .h(px(PATH_BAR_HEIGHT_PX))
        .flex_shrink_0()
        .w_full()
        .px_2()
        .bg(t.bg_toolbar)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .on_click(cx.listener(move |this, _ev, _window, cx| {
            this.active_pane = pane_id;
            let buf = this.pane_state(pane_id).tab().uri.display_path();
            this.input_mode = InputMode::path_edit(buf);
            cx.notify();
        }));

    let mut crumbs_row = div()
        .flex()
        .items_center()
        .gap_0p5()
        .min_w_0()
        .overflow_hidden();
    for (ix, (label, target_uri)) in crumbs.into_iter().enumerate() {
        let is_last = ix == last_ix;
        if ix > 1 {
            crumbs_row = crumbs_row.child(div().text_xs().text_color(t.text_muted).child("/"));
        }
        crumbs_row = crumbs_row.child(
            div()
                .id(SharedString::from(format!(
                    "{}-crumb-{ix}",
                    pane_id.element_key()
                )))
                .px_1p5()
                .py_0p5()
                .rounded(px(4.0))
                .cursor_pointer()
                .text_xs()
                .when(is_last && is_active, |el| {
                    el.font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(t.text_primary)
                })
                .when(is_last && !is_active, |el| el.text_color(t.text_secondary))
                .when(!is_last, |el| {
                    el.text_color(t.text_secondary)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.active_pane = pane_id;
                        this.navigate_pane(pane_id, target_uri.clone(), true, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(label),
        );
    }

    row = row.child(crumbs_row).child(
        div()
            .id(SharedString::from(format!("{}-pin", pane_id.element_key())))
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(t.bg_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _ev, _w, cx| {
                    this.active_pane = pane_id;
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
    );

    row.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn header_cell(
    pane_id: PaneId,
    id: &'static str,
    label: &'static str,
    field: SortField,
    active_field: SortField,
    direction: SortDirection,
    flex_grow: bool,
    width: Option<f32>,
    t: crate::theme::Theme,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let indicator = if active_field == field {
        match direction {
            SortDirection::Ascending => " ▲",
            SortDirection::Descending => " ▼",
        }
    } else {
        ""
    };

    div()
        .id(SharedString::from(format!("{}-{id}", pane_id.element_key())))
        .when(flex_grow, |el| el.flex_1().min_w_0())
        .when_some(width, |el, w| el.w(px(w)).flex_shrink_0().justify_end())
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(|s| s.text_color(t.text_primary))
        .on_click(cx.listener(move |this, _ev, _window, cx| {
            this.active_pane = pane_id;
            this.set_sort_field(pane_id, field, cx);
        }))
        .child(format!("{label}{indicator}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marquee_hits_list_view() {
        assert_eq!(
            compute_marquee_hits((10.0, 27.0, 120.0, 80.0), ViewMode::List, 10, 800.0, 4, 140.0),
            vec![1, 2, 3]
        );
        // Reverse drag yields identical hits.
        assert_eq!(
            compute_marquee_hits((120.0, 80.0, 10.0, 27.0), ViewMode::List, 10, 800.0, 4, 140.0),
            vec![1, 2, 3]
        );
        // Clamps to visible_len.
        assert_eq!(
            compute_marquee_hits((0.0, 26.0, 50.0, 500.0), ViewMode::List, 3, 800.0, 4, 140.0),
            vec![1, 2]
        );
    }

    #[test]
    fn marquee_hits_grid_view_multi_row_and_gaps() {
        // viewport_w = 456 -> inner = 432, 4 cols with 3*8=24 gaps -> col_w = 102.
        // Row 0: y in [4, 134], Row 1: y in [144, 274] (row_h = 140).
        // Drag touching cols 1..=2 across rows 0 and 1.
        let hits = compute_marquee_hits(
            (150.0, 50.0, 280.0, 200.0),
            ViewMode::Grid,
            10,
            456.0,
            4,
            140.0,
        );
        assert_eq!(hits, vec![1, 2, 5, 6]);

        // Vertical drag solely inside the 8px horizontal gap between col 0 (12..114) and col 1 (122..224).
        let gap_hits = compute_marquee_hits(
            (116.0, 10.0, 120.0, 200.0),
            ViewMode::Grid,
            10,
            456.0,
            4,
            140.0,
        );
        assert!(gap_hits.is_empty());

        // Partial last row (only indices 8 and 9 exist).
        let last_hits = compute_marquee_hits(
            (0.0, 290.0, 456.0, 400.0),
            ViewMode::Grid,
            10,
            456.0,
            4,
            140.0,
        );
        assert_eq!(last_hits, vec![8, 9]);
    }

    #[test]
    fn validate_internal_drop_rejects_self_descendant_and_same_parent() {
        use std::path::Path;
        let folder = ScribaUri::from_local_path(Path::new("/tmp/a/dir"));
        let child_dir = ScribaUri::from_local_path(Path::new("/tmp/a/dir/sub"));
        let sibling_dir = ScribaUri::from_local_path(Path::new("/tmp/a/other"));
        let parent_dir = ScribaUri::from_local_path(Path::new("/tmp/a"));
        let file = ScribaUri::from_local_path(Path::new("/tmp/a/file.txt"));

        // Self-drop rejected
        assert!(validate_internal_drop(&[(folder.clone(), true)], &folder).is_empty());
        // Descendant drop rejected
        assert!(validate_internal_drop(&[(folder.clone(), true)], &child_dir).is_empty());
        // Same-parent drop rejected
        assert!(validate_internal_drop(&[(file.clone(), false)], &parent_dir).is_empty());
        // Valid move into sibling folder accepted
        let ok = validate_internal_drop(&[(folder, true), (file.clone(), false)], &sibling_dir);
        assert_eq!(ok.len(), 2);
        // Dropping file into folder inside same parent accepted
        assert_eq!(
            validate_internal_drop(&[(file, false)], &child_dir).len(),
            1
        );
    }

    #[test]
    fn validate_external_drop_rejects_self_descendant_and_same_parent() {
        use std::path::PathBuf;
        let folder = PathBuf::from("/tmp/a/dir");
        let child_dir_uri = ScribaUri::from_local_path(&PathBuf::from("/tmp/a/dir/sub"));
        let folder_uri = ScribaUri::from_local_path(&folder);
        let parent_uri = ScribaUri::from_local_path(&PathBuf::from("/tmp/a"));
        let sibling_uri = ScribaUri::from_local_path(&PathBuf::from("/tmp/a/other"));
        let file = PathBuf::from("/tmp/a/file.txt");

        assert!(validate_external_drop(std::slice::from_ref(&folder), &folder_uri).is_empty());
        assert!(validate_external_drop(std::slice::from_ref(&folder), &child_dir_uri).is_empty());
        assert!(validate_external_drop(std::slice::from_ref(&file), &parent_uri).is_empty());
        assert_eq!(
            validate_external_drop(&[folder, file.clone()], &sibling_uri).len(),
            2
        );
        assert_eq!(validate_external_drop(&[file], &child_dir_uri).len(), 1);
    }
}
