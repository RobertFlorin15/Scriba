use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px, uniform_list,
};
use scriba_core::{FileKind, SortDirection, SortField};

use crate::format::{format_modified, format_size, format_unix_mode};
use crate::state::{InputMode, PaneId};
use crate::theme::{HEADER_HEIGHT_PX, PATH_BAR_HEIGHT_PX, ROW_HEIGHT_PX};
use crate::views::workspace_view::WorkspaceView;

/// Renders one browser pane: path/breadcrumb bar, sortable column headers, and
/// virtualized `uniform_list` capable of 120Hz+ rendering over 50k+ files.
pub fn render_pane(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let is_active = view.active_pane == pane_id;
    let pane = view.pane_state(pane_id);
    let tab = pane.tab();
    let visible_len = tab.model.visible_indices.len();
    let sort = tab.model.sort;
    let scroll_handle = tab.scroll_handle.clone();
    let show_split_accent = view.split_enabled;

    let path_bar = render_path_bar(view, pane_id, is_active, cx);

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
            "Modified",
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
                .font_family("monospace")
                .child("Mode"),
        );

    let list_body: AnyElement = if let Some(err) = &tab.model.error {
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
    } else if visible_len == 0 && !tab.model.loading {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(t.text_muted)
            .child(if tab.model.filter.query.is_empty() {
                "Empty directory"
            } else {
                "No entries match filter"
            })
            .into_any_element()
    } else {
        let list_id = SharedString::from(format!("{}-list", pane_id.element_key()));
        uniform_list(
            list_id,
            visible_len,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let t = this.theme;
                let pane_is_active = this.active_pane == pane_id;
                let model = &this.pane_state(pane_id).tab().model;
                let selected_row = model.selected_row;
                let mut rows = Vec::with_capacity(range.len());

                for row_ix in range {
                    let Some(entry) = model.entry_at(row_ix) else {
                        continue;
                    };
                    let is_selected = selected_row == Some(row_ix);
                    let is_dir = entry.is_dir_like();
                    let kind_label = entry.kind.short_label();

                    let (badge_color, name_color) = match entry.kind {
                        FileKind::Directory | FileKind::MountPoint => {
                            (t.accent_dir, t.text_primary)
                        }
                        FileKind::Symlink { broken: true, .. } => (t.danger, t.danger),
                        FileKind::Symlink { .. } => (t.accent_symlink, t.accent_symlink),
                        _ if entry.unix_mode.is_some_and(|m| m & 0o111 != 0) => {
                            (t.accent_exec, t.accent_exec)
                        }
                        _ if entry.is_hidden => (t.text_muted, t.text_secondary),
                        _ => (t.text_muted, t.text_primary),
                    };

                    let display_name = match &entry.symlink_target {
                        Some(target) => format!("{} -> {target}", entry.name),
                        None => entry.name.clone(),
                    };

                    let size_str = format_size(entry.size, is_dir);
                    let mod_str = format_modified(entry.modified);
                    let mode_str = format_unix_mode(entry.unix_mode);
                    let entry_uri = entry.uri.clone();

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
                            .when(is_selected && pane_is_active, |el| el.bg(t.bg_selected))
                            .when(is_selected && !pane_is_active, |el| {
                                el.bg(t.bg_selected_inactive)
                            })
                            .when(!is_selected, |el| el.hover(|s| s.bg(t.bg_hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                                    this.active_pane = pane_id;
                                    this.pane_state_mut(pane_id).tab_mut().model.selected_row =
                                        Some(row_ix);
                                    if ev.click_count >= 2 && is_dir {
                                        this.navigate_pane(pane_id, entry_uri.clone(), true, cx);
                                    } else {
                                        cx.notify();
                                    }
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
                                            .w(px(30.0))
                                            .flex_shrink_0()
                                            .text_center()
                                            .py_0p5()
                                            .rounded(px(2.0))
                                            .bg(t.bg_badge)
                                            .font_family("monospace")
                                            .text_color(badge_color)
                                            .child(kind_label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(name_color)
                                            .child(display_name),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(82.0))
                                    .flex_shrink_0()
                                    .text_right()
                                    .font_family("monospace")
                                    .text_color(t.text_secondary)
                                    .child(size_str),
                            )
                            .child(
                                div()
                                    .w(px(132.0))
                                    .flex_shrink_0()
                                    .text_right()
                                    .font_family("monospace")
                                    .text_color(t.text_secondary)
                                    .child(mod_str),
                            )
                            .child(
                                div()
                                    .w(px(90.0))
                                    .flex_shrink_0()
                                    .text_right()
                                    .font_family("monospace")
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
    };

    // Inline prompt strip for Filter / NewFolder / Rename when active in this pane.
    let inline_prompt = if is_active {
        render_inline_prompt(view)
    } else {
        None
    };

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
            cx.listener(move |this, _ev, _window, cx| {
                if this.active_pane != pane_id {
                    this.active_pane = pane_id;
                    cx.notify();
                }
            }),
        )
        .child(path_bar)
        .when_some(inline_prompt, |el, prompt| el.child(prompt))
        .child(header)
        .child(
            // Crucial flexbox guard: `flex_1 + min_h_0 + overflow_hidden` bounds `uniform_list`.
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(list_body),
        )
        .into_any_element()
}

fn render_path_bar(
    view: &WorkspaceView,
    pane_id: PaneId,
    is_active: bool,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let uri = &view.pane_state(pane_id).tab().uri;

    if is_active
        && let InputMode::PathEdit { buffer } = &view.input_mode
    {
        return div()
            .h(px(PATH_BAR_HEIGHT_PX))
            .flex_shrink_0()
            .w_full()
            .px_2()
            .bg(t.bg_toolbar)
            .border_b_1()
            .border_color(t.border_focused)
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .h(px(22.0))
                    .px_2()
                    .rounded(px(3.0))
                    .bg(t.bg_input)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_family("monospace")
                    .text_color(t.text_primary)
                    .child(format!("{buffer}▏")),
            )
            .into_any_element();
    }

    let crumbs = uri.breadcrumbs();
    let last_ix = crumbs.len().saturating_sub(1);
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
        .gap_0p5()
        .overflow_hidden()
        .on_click(cx.listener(move |this, _ev, _window, cx| {
            this.active_pane = pane_id;
            let buf = this.pane_state(pane_id).tab().uri.display_path();
            this.input_mode = InputMode::PathEdit { buffer: buf };
            cx.notify();
        }));

    for (ix, (label, target_uri)) in crumbs.into_iter().enumerate() {
        let is_last = ix == last_ix;
        if ix > 1 {
            row = row.child(div().text_xs().text_color(t.text_muted).child("/"));
        }
        row = row.child(
            div()
                .id(SharedString::from(format!(
                    "{}-crumb-{ix}",
                    pane_id.element_key()
                )))
                .px_1p5()
                .py_0p5()
                .rounded(px(3.0))
                .cursor_pointer()
                .text_xs()
                .font_family("monospace")
                .when(is_last, |el| el.text_color(t.text_primary))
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

    row.into_any_element()
}

fn render_inline_prompt(view: &WorkspaceView) -> Option<AnyElement> {
    let t = view.theme;
    let (label, buffer) = match &view.input_mode {
        InputMode::Filter { buffer } => ("FILTER", buffer),
        InputMode::NewFolder { buffer } => ("NEW DIR", buffer),
        InputMode::Rename { buffer, .. } => ("RENAME", buffer),
        InputMode::None | InputMode::PathEdit { .. } => return None,
    };

    Some(
        div()
            .h(px(28.0))
            .flex_shrink_0()
            .w_full()
            .px_2()
            .bg(t.bg_input)
            .border_b_1()
            .border_color(t.border_focused)
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded(px(2.0))
                    .bg(t.bg_selected)
                    .font_family("monospace")
                    .text_color(t.accent)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .font_family("monospace")
                    .text_color(t.text_primary)
                    .child(format!("{buffer}▏")),
            )
            .child(
                div()
                    .text_color(t.text_muted)
                    .child("Enter confirm · Esc cancel"),
            )
            .into_any_element(),
    )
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
