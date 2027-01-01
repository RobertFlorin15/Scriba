use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Point, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use scriba_core::{
    ArchiveFormat, ConflictResolution, DirStats, FileOperation, OpState, ScribaUri, SortDirection,
    SortField, VfsEntry, is_archive_filename,
};

use crate::format::{format_modified, format_size, format_unix_mode};
use crate::icons::{
    ICON_CLOSE_SM_SVG, ICON_EXTERNAL_LINK_SVG, ICON_GDRIVE_SVG, ICON_GITHUB_SVG,
    render_entry_icon, render_mono_svg,
};
use crate::state::{InputMode, PaneId, TextEditState};
use crate::theme::Theme;
use crate::views::workspace_view::{CloneScope, GDriveLoginField, WorkspaceView};

/// Renders the bottom ops progress drawer when background file operations exist.
pub fn render_ops_drawer(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    if view.op_progress.is_empty() {
        return None;
    }
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let mut rows = Vec::new();

    for (op_id, prog) in &view.op_progress {
        let id = *op_id;
        let is_paused = prog.state == OpState::Paused;
        let is_active = matches!(
            prog.state,
            OpState::Queued | OpState::Running | OpState::Paused | OpState::WaitingForConflict
        );
        let pct = match prog.bytes_total {
            Some(total) if total > 0 => ((prog.bytes_done as f64 / total as f64) * 100.0).min(100.0) as u32,
            _ => 0,
        };
        let status_label = match &prog.state {
            OpState::Queued => "Queued".to_string(),
            OpState::Running => format!(
                "{pct}%  {}/s",
                format_size(prog.bytes_per_sec, false)
            ),
            OpState::Paused => "Paused".to_string(),
            OpState::WaitingForConflict => "Waiting for conflict…".to_string(),
            OpState::Completed => "Done".to_string(),
            OpState::Cancelled => "Cancelled".to_string(),
            OpState::Failed(err) => format!("Failed: {err}"),
        };

        rows.push(
            div()
                .id(SharedString::from(format!("op-row-{}", id.0)))
                .h(px(26.0))
                .px_2p5()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .text_xs()
                .border_t_1()
                .border_color(t.border_subtle)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(div().text_color(t.text_primary).child(prog.label.clone()))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_color(match prog.state {
                                    OpState::Failed(_) => t.danger,
                                    OpState::Completed => t.accent_exec,
                                    _ => t.text_secondary,
                                })
                                .child(status_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .children(if is_active {
                            vec![
                                div()
                                    .id(SharedString::from(format!("op-pause-{}", id.0)))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(3.0))
                                    .bg(t.bg_badge)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                                        if is_paused {
                                            this.services.ops.resume(id);
                                        } else {
                                            this.services.ops.pause(id);
                                        }
                                        cx.notify();
                                    }))
                                    .child(if is_paused { "Resume" } else { "Pause" })
                                    .into_any_element(),
                                div()
                                    .id(SharedString::from(format!("op-cancel-{}", id.0)))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(3.0))
                                    .bg(t.bg_badge)
                                    .text_color(t.danger)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                                        this.services.ops.cancel(id);
                                        cx.notify();
                                    }))
                                    .child("Cancel")
                                    .into_any_element(),
                            ]
                        } else {
                            vec![
                                div()
                                    .id(SharedString::from(format!("op-dismiss-{}", id.0)))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(3.0))
                                    .bg(t.bg_badge)
                                    .text_color(t.text_muted)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                                        this.op_progress.remove(&id);
                                        cx.notify();
                                    }))
                                    .child("Dismiss")
                                    .into_any_element(),
                            ]
                        }),
                ),
        );
    }

    Some(
        div()
            .flex_shrink_0()
            .w_full()
            .bg(t.bg_panel)
            .border_t_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element(),
    )
}

/// Renders the modal conflict resolution dialog when a destination file already exists.
pub fn render_conflict_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let req = view.active_conflict.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let src_name = req.source.file_name().unwrap_or_default();
    let dst_path = req.destination.display_path();
    let src_sz = format_size(req.source_size, false);
    let dst_sz = format_size(req.dest_size, false);

    Some(
        div()
            .id("conflict-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(460.0))
                    .p_4()
                    .rounded(px(6.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("File Already Exists"),
                    )
                    .child(
                        div()
                            .text_color(t.text_secondary)
                            .child(format!("Destination: {dst_path}")),
                    )
                    .child(
                        div()
                            .font_family(mono)
                            .text_color(t.text_muted)
                            .child(format!("Source: {src_name} ({src_sz})   Existing: {dst_sz}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(conflict_btn("cf-overwrite", "Overwrite", t, cx.listener(|this, _e, _w, cx| {
                                this.answer_conflict(ConflictResolution::Overwrite, false, cx);
                            })))
                            .child(conflict_btn("cf-overwrite-all", "Overwrite All", t, cx.listener(|this, _e, _w, cx| {
                                this.answer_conflict(ConflictResolution::Overwrite, true, cx);
                            })))
                            .child(conflict_btn("cf-skip", "Skip", t, cx.listener(|this, _e, _w, cx| {
                                this.answer_conflict(ConflictResolution::Skip, false, cx);
                            })))
                            .child(conflict_btn("cf-rename", "Keep Both", t, cx.listener(|this, _e, _w, cx| {
                                let alt = this
                                    .active_conflict
                                    .as_ref()
                                    .and_then(|r| r.destination.file_name())
                                    .map(|n| {
                                        if let Some(dot) = n.rfind('.')
                                            && dot > 0
                                        {
                                            format!("{} (copy).{}", &n[..dot], &n[dot + 1..])
                                        } else {
                                            format!("{n} (copy)")
                                        }
                                    })
                                    .unwrap_or_else(|| "copy".into());
                                this.answer_conflict(ConflictResolution::Rename(alt), false, cx);
                            })))
                            .child(conflict_btn("cf-cancel", "Cancel", t, cx.listener(|this, _e, _w, cx| {
                                this.answer_conflict(ConflictResolution::CancelAll, false, cx);
                            }))),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders the "Open With..." application picker modal.
pub fn render_open_with_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let modal = view.open_with_modal.as_ref()?;
    let t = view.theme;

    let mut list = div().flex().flex_col().gap_1().max_h(px(260.0)).overflow_hidden();
    if modal.apps.is_empty() {
        list = list.child(
            div()
                .py_2()
                .text_xs()
                .text_color(t.text_muted)
                .child("No installed handlers found for this MIME type."),
        );
    } else {
        for (ix, app) in modal.apps.iter().enumerate() {
            let app_id = app.id.clone();
            let app_id_def = app.id.clone();
            let mime = modal.mime.clone();
            let uri = modal.uri.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("openwith-{ix}")))
                    .h(px(28.0))
                    .px_2()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .bg(t.bg_canvas)
                    .hover(|s| s.bg(t.bg_hover))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(t.text_primary)
                            .child(app.name.clone())
                            .when(app.is_default, |el| {
                                el.child(
                                    div()
                                        .px_1()
                                        .rounded(px(2.0))
                                        .bg(t.bg_selected)
                                        .text_color(t.accent)
                                        .child("default"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("ow-def-{ix}")))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(3.0))
                                    .bg(t.bg_badge)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.set_default_and_open(mime.clone(), app_id_def.clone(), uri.clone(), cx);
                                    }))
                                    .child("Set Default"),
                            ),
                    )
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_with_app(app_id.clone(), modal_uri_clone(this), cx);
                    })),
            );
        }
    }

    Some(
        div()
            .id("open-with-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.open_with_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("open-with-card")
                    .w(px(420.0))
                    .p_4()
                    .rounded(px(6.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(format!("Open With… ({})", modal.mime)),
                            )
                            .child(
                                div()
                                    .id("ow-close")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(3.0))
                                    .bg(t.bg_badge)
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.open_with_modal = None;
                                        cx.notify();
                                    }))
                                    .child("Esc"),
                            ),
                    )
                    .child(list),
            )
            .into_any_element(),
    )
}

fn modal_uri_clone(view: &WorkspaceView) -> scriba_core::ScribaUri {
    view.open_with_modal
        .as_ref()
        .map(|m| m.uri.clone())
        .unwrap_or_else(|| view.active_pane_state().tab().uri.clone())
}

fn conflict_btn(
    id: &'static str,
    label: &'static str,
    t: crate::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_2p5()
        .py_1()
        .rounded(px(3.0))
        .bg(t.bg_badge)
        .text_color(t.text_primary)
        .cursor_pointer()
        .hover(|s| s.bg(t.bg_selected))
        .on_click(on_click)
        .child(label)
}

/// Renders the credential / LUKS passphrase modal dialog.
pub fn render_auth_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let auth = view.auth_modal.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let masked = "•".repeat(auth.password_buf.chars().count());
    let need_user = auth.needs_username;

    Some(
        div()
            .id("auth-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(420.0))
                    .p_4()
                    .rounded(px(6.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(auth.title.clone()),
                    )
                    .child(div().text_color(t.text_secondary).child(auth.message.clone()))
                    .when(need_user, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_color(t.text_muted).child("Username"))
                                .child(
                                    div()
                                        .h(px(26.0))
                                        .px_2()
                                        .rounded(px(3.0))
                                        .bg(t.bg_input)
                                        .border_1()
                                        .border_color(if auth.editing_username {
                                            t.border_focused
                                        } else {
                                            t.border
                                        })
                                        .flex()
                                        .items_center()
                                        .font_family(mono.clone())
                                        .text_color(t.text_primary)
                                        .child(auth.username_buf.clone()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_color(t.text_muted).child("Passphrase / Password"))
                            .child(
                                div()
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded(px(3.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(if !auth.editing_username {
                                        t.border_focused
                                    } else {
                                        t.border
                                    })
                                    .flex()
                                    .items_center()
                                    .font_family(mono)
                                    .text_color(t.text_primary)
                                    .child(format!("{masked}▏")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(conflict_btn(
                                "auth-cancel",
                                "Cancel",
                                t,
                                cx.listener(|this, _e, _w, cx| {
                                    this.cancel_auth_modal(cx);
                                }),
                            ))
                            .child(conflict_btn(
                                "auth-submit",
                                "Unlock / Connect",
                                t,
                                cx.listener(|this, _e, _w, cx| {
                                    this.submit_auth_modal(cx);
                                }),
                            )),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders a single-line editable text line with sliding window, selection highlight, and caret.
pub fn render_text_edit_line(
    edit: &TextEditState,
    max_chars: usize,
    caret_h: f32,
    t: Theme,
) -> AnyElement {
    let char_bounds: Vec<usize> = edit
        .text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(edit.text.len()))
        .collect();
    let total_chars = char_bounds.len() - 1;
    let byte_to_char = |b: usize| -> usize {
        char_bounds
            .binary_search(&b.min(edit.text.len()))
            .unwrap_or_else(|i| i.min(total_chars))
    };

    let cursor_ch = byte_to_char(edit.cursor);
    let max_chars = max_chars.max(4);
    let (start_ch, end_ch) = if total_chars <= max_chars {
        (0, total_chars)
    } else {
        let mut s = cursor_ch.saturating_sub(max_chars / 2);
        if s + max_chars > total_chars {
            s = total_chars - max_chars;
        }
        (s, s + max_chars)
    };

    let (lo_b, hi_b) = edit.selection_range().unwrap_or((edit.cursor, edit.cursor));
    let lo_ch = byte_to_char(lo_b).clamp(start_ch, end_ch);
    let hi_ch = byte_to_char(hi_b).clamp(start_ch, end_ch);
    let cursor_clamped = cursor_ch.clamp(start_ch, end_ch);

    let vis_before = &edit.text[char_bounds[start_ch]..char_bounds[lo_ch]];
    let vis_selected = &edit.text[char_bounds[lo_ch]..char_bounds[hi_ch]];
    let vis_after = &edit.text[char_bounds[hi_ch]..char_bounds[end_ch]];

    let sel_bg = gpui::Hsla {
        a: if t.is_dark { 0.36 } else { 0.28 },
        ..t.accent
    };
    let caret = || {
        div()
            .w(px(1.5))
            .h(px(caret_h))
            .bg(t.text_primary)
            .flex_shrink_0()
    };

    let mut row = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .overflow_hidden();

    if !vis_before.is_empty() {
        row = row.child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_color(t.text_primary)
                .child(vis_before.to_string()),
        );
    }

    if edit.selection_range().is_some() {
        if cursor_clamped == lo_ch {
            row = row.child(caret());
        }
        if !vis_selected.is_empty() {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .rounded(px(2.0))
                    .bg(sel_bg)
                    .text_color(t.text_primary)
                    .child(vis_selected.to_string()),
            );
        }
        if cursor_clamped == hi_ch {
            row = row.child(caret());
        }
    } else {
        row = row.child(caret());
    }

    if !vis_after.is_empty() {
        row = row.child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_color(t.text_primary)
                .child(vis_after.to_string()),
        );
    }

    row.into_any_element()
}

/// Renders a clean GNOME-style popup dialog for New Folder, New File, and Rename.
pub fn render_name_dialog(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let (title, field_label, confirm_label, edit, current_name) = match &view.input_mode {
        InputMode::NewFolder(edit) => (
            "New Folder",
            "Folder Name",
            "Create",
            edit,
            None,
        ),
        InputMode::NewFile(edit) => (
            "New File",
            "File Name",
            "Create",
            edit,
            None,
        ),
        InputMode::Rename { target, edit } => (
            "Rename",
            "Name",
            "Rename",
            edit,
            target.file_name(),
        ),
        _ => return None,
    };

    let t = view.theme;
    let trimmed = edit.text.trim();
    let entries = &view.active_pane_state().tab().model.entries;
    let validation_error: Option<&'static str> = if trimmed.contains('/') {
        Some("Name cannot contain \u{201C}/\u{201D}")
    } else if !trimmed.is_empty()
        && current_name.as_deref() != Some(trimmed)
        && entries.iter().any(|e| e.name == trimmed)
    {
        Some("An item with this name already exists")
    } else {
        None
    };
    let can_submit = !trimmed.is_empty() && validation_error.is_none();

    Some(
        div()
            .id("name-dialog-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000066))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.input_mode = InputMode::None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("name-dialog-card")
                    .w(px(380.0))
                    .p_5()
                    .rounded(px(12.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_base()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .w_full()
                                    .min_h(px(54.0))
                                    .px(px(14.0))
                                    .py(px(8.0))
                                    .rounded(px(12.0))
                                    .bg(if t.is_dark { t.bg_hover } else { t.bg_input })
                                    .border_2()
                                    .border_color(if validation_error.is_some() {
                                        t.danger
                                    } else {
                                        t.border_focused
                                    })
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .gap(px(2.0))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(t.text_secondary)
                                            .child(field_label),
                                    )
                                    .child(
                                        div()
                                            .h(px(20.0))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .text_sm()
                                            .overflow_hidden()
                                            .child(render_text_edit_line(edit, 36, 16.0, t)),
                                    ),
                            )
                            .when_some(validation_error, |el, msg| {
                                el.child(div().text_xs().text_color(t.danger).child(msg))
                            }),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap_2p5()
                            .child(
                                div()
                                    .id("name-dialog-cancel")
                                    .h(px(32.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_badge)
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.input_mode = InputMode::None;
                                        cx.notify();
                                    }))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("name-dialog-confirm")
                                    .h(px(32.0))
                                    .rounded(px(7.0))
                                    .bg(t.accent)
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.on_accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(can_submit, |el| {
                                        el.cursor_pointer().on_click(cx.listener(
                                            |this, _ev, _w, cx| {
                                                this.commit_input(cx);
                                            },
                                        ))
                                    })
                                    .when(!can_submit, |el| el.opacity(0.45))
                                    .child(confirm_label),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders a floating auto-dismissing toast pill at the bottom of the pane.
pub fn render_toast(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let toast = view.toast.as_ref()?;
    let t = view.theme;
    let has_undo = toast
        .undo_trash_paths
        .as_ref()
        .is_some_and(|p| !p.is_empty());

    let pill_bg = if t.is_dark { t.bg_selected } else { t.bg_panel };
    let border_color = if toast.is_error { t.danger } else { t.border };
    let text_color = if toast.is_error {
        t.danger
    } else {
        t.text_primary
    };

    Some(
        div()
            .absolute()
            .bottom(px(18.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("scriba-toast")
                    .h(px(38.0))
                    .pl_4()
                    .pr_2()
                    .rounded(px(999.0))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(border_color)
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .max_w(px(380.0))
                            .truncate()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_color)
                            .child(toast.message.clone()),
                    )
                    .when(has_undo, |el| {
                        el.child(
                            div()
                                .id("toast-undo")
                                .h(px(26.0))
                                .px_3()
                                .flex_shrink_0()
                                .rounded(px(999.0))
                                .bg(t.bg_badge)
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg_hover))
                                .on_click(cx.listener(|this, _ev, _w, cx| {
                                    this.undo_last_trash(cx);
                                }))
                                .child("Undo"),
                        )
                    })
                    .child(
                        div()
                            .id("toast-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex_shrink_0()
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(|this, _ev, _w, cx| {
                                this.dismiss_toast(cx);
                            }))
                            .child(render_mono_svg(ICON_CLOSE_SM_SVG, 12.0, t.text_secondary)),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders the GitHub Sign-In modal (1-click `gh` CLI import + Personal Access Token).
pub fn render_github_login_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let modal = view.github_login_modal.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let masked = "•".repeat(modal.token_buf.chars().count());
    let loading = modal.loading;
    let can_submit = !loading && !modal.token_buf.trim().is_empty();

    Some(
        div()
            .id("gh-login-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.github_login_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("gh-login-card")
                    .w(px(430.0))
                    .p_4()
                    .rounded(px(10.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(render_mono_svg(ICON_GITHUB_SVG, 16.0, t.text_primary))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Sign in to GitHub"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("gh-login-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.github_login_modal = None;
                                        cx.notify();
                                    }))
                                    .child(render_mono_svg(ICON_CLOSE_SM_SVG, 12.0, t.text_secondary)),
                            ),
                    )
                    .when(view.github_gh_available, |el| {
                        el.child(
                            div()
                                .id("gh-login-cli")
                                .h(px(34.0))
                                .px_3()
                                .rounded(px(6.0))
                                .bg(t.accent)
                                .text_color(t.on_accent)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .when(!loading, |el| {
                                    el.cursor_pointer().on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.github_sign_in_gh_cli(cx);
                                    }))
                                })
                                .when(loading, |el| el.opacity(0.6))
                                .child(render_mono_svg(
                                    ICON_GITHUB_SVG,
                                    13.0,
                                    t.on_accent,
                                ))
                                .child(if loading {
                                    "Connecting…"
                                } else {
                                    "Connect with GitHub CLI (gh)"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().h(px(1.0)).bg(t.border))
                                .child(div().text_size(px(10.0)).text_color(t.text_muted).child("OR"))
                                .child(div().flex_1().h(px(1.0)).bg(t.border)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_color(t.text_secondary)
                                            .child("Personal Access Token (repo, read:org)"),
                                    )
                                    .child(
                                        div()
                                            .id("gh-login-create-pat")
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_color(t.accent)
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.85))
                                            .on_click(cx.listener(|this, _ev, _w, cx| {
                                                this.open_url_external(
                                                    "https://github.com/settings/tokens/new?scopes=repo,read:org&description=Scriba",
                                                    cx,
                                                );
                                            }))
                                            .child("Create token")
                                            .child(render_mono_svg(ICON_EXTERNAL_LINK_SVG, 10.0, t.accent)),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded(px(6.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border_focused)
                                    .flex()
                                    .items_center()
                                    .font_family(mono)
                                    .overflow_hidden()
                                    .when(modal.token_buf.is_empty(), |el| {
                                        el.child(div().w(px(1.5)).h(px(14.0)).mr_0p5().bg(t.accent))
                                            .child(
                                                div()
                                                    .text_color(t.text_muted)
                                                    .child("Paste ghp_… or github_pat_… (Ctrl+V)"),
                                            )
                                    })
                                    .when(!modal.token_buf.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .truncate()
                                                .text_color(t.text_primary)
                                                .child(format!("{masked}▏")),
                                        )
                                    }),
                            ),
                    )
                    .when_some(modal.error.as_ref(), |el, err| {
                        el.child(div().text_color(t.danger).child(err.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .pt_1()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(t.text_muted)
                                    .child("Stored securely in GNOME Keyring"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(conflict_btn(
                                        "gh-login-cancel",
                                        "Cancel",
                                        t,
                                        cx.listener(|this, _ev, _w, cx| {
                                            this.github_login_modal = None;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .id("gh-login-submit")
                                            .px_3()
                                            .py_1()
                                            .rounded(px(4.0))
                                            .bg(if can_submit { t.accent } else { t.bg_badge })
                                            .text_color(if can_submit {
                                                t.on_accent
                                            } else {
                                                t.text_muted
                                            })
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .when(can_submit, |el| {
                                                el.cursor_pointer().on_click(cx.listener(
                                                    |this, _ev, _w, cx| {
                                                        this.github_sign_in_token(cx);
                                                    },
                                                ))
                                            })
                                            .child(if loading { "Signing in…" } else { "Sign In" }),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders the repository clone dialog targeting a local filesystem path.
pub fn render_clone_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let modal = view.github_clone_modal.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let trimmed = modal.dest_buf.trim();
    let exists = !trimmed.is_empty() && std::path::Path::new(trimmed).exists();
    let can_clone = !modal.cloning && !trimmed.is_empty() && !exists;

    let card_width = if modal.subpath.is_some() { 480.0 } else { 460.0 };
    let submit_label = if modal.cloning {
        "Cloning…"
    } else if modal.subpath.is_some() {
        match modal.scope {
            CloneScope::Partial => "Clone Partial",
            CloneScope::Full => "Clone Full",
        }
    } else {
        "Clone"
    };

    Some(
        div()
            .id("gh-clone-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    if this.github_clone_modal.as_ref().is_some_and(|m| !m.cloning) {
                        this.github_clone_modal = None;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .id("gh-clone-card")
                    .w(px(card_width))
                    .p_4()
                    .rounded(px(10.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(render_mono_svg(ICON_GITHUB_SVG, 16.0, t.text_primary))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(format!("Clone {}", modal.repo_full_name)),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .truncate()
                            .child(modal.clone_url.clone()),
                    )
                    .when_some(modal.subpath.as_ref(), |el, subpath| {
                        let partial_active = modal.scope == CloneScope::Partial;
                        let full_active = modal.scope == CloneScope::Full;
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_color(t.text_secondary)
                                        .child("Choose clone type"),
                                )
                                .child(
                                    div()
                                        .grid()
                                        .grid_cols(2)
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("gh-clone-scope-partial")
                                                .p_2p5()
                                                .rounded(px(8.0))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .overflow_hidden()
                                                .cursor_pointer()
                                                .when(partial_active, |c| {
                                                    c.bg(t.bg_selected)
                                                        .border_2()
                                                        .border_color(t.border_focused)
                                                })
                                                .when(!partial_active, |c| {
                                                    c.bg(t.bg_input)
                                                        .border_1()
                                                        .border_color(t.border)
                                                        .hover(|s| s.bg(t.bg_hover))
                                                })
                                                .on_click(cx.listener(|this, _ev, _w, cx| {
                                                    if let Some(m) = &mut this.github_clone_modal
                                                        && !m.cloning
                                                    {
                                                        m.scope = CloneScope::Partial;
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .w(px(12.0))
                                                                .h(px(12.0))
                                                                .rounded_full()
                                                                .border_1()
                                                                .border_color(if partial_active {
                                                                    t.accent
                                                                } else {
                                                                    t.text_muted
                                                                })
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .flex_shrink_0()
                                                                .when(partial_active, |dot| {
                                                                    dot.child(
                                                                        div()
                                                                            .w(px(6.0))
                                                                            .h(px(6.0))
                                                                            .rounded_full()
                                                                            .bg(t.accent),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(t.text_primary)
                                                                .child("Partial clone"),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(10.5))
                                                        .text_color(if partial_active {
                                                            t.accent
                                                        } else {
                                                            t.text_secondary
                                                        })
                                                        .truncate()
                                                        .child(subpath.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(t.text_muted)
                                                        .child("Only this subfolder (--sparse)"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("gh-clone-scope-full")
                                                .p_2p5()
                                                .rounded(px(8.0))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .overflow_hidden()
                                                .cursor_pointer()
                                                .when(full_active, |c| {
                                                    c.bg(t.bg_selected)
                                                        .border_2()
                                                        .border_color(t.border_focused)
                                                })
                                                .when(!full_active, |c| {
                                                    c.bg(t.bg_input)
                                                        .border_1()
                                                        .border_color(t.border)
                                                        .hover(|s| s.bg(t.bg_hover))
                                                })
                                                .on_click(cx.listener(|this, _ev, _w, cx| {
                                                    if let Some(m) = &mut this.github_clone_modal
                                                        && !m.cloning
                                                    {
                                                        m.scope = CloneScope::Full;
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .w(px(12.0))
                                                                .h(px(12.0))
                                                                .rounded_full()
                                                                .border_1()
                                                                .border_color(if full_active {
                                                                    t.accent
                                                                } else {
                                                                    t.text_muted
                                                                })
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .flex_shrink_0()
                                                                .when(full_active, |dot| {
                                                                    dot.child(
                                                                        div()
                                                                            .w(px(6.0))
                                                                            .h(px(6.0))
                                                                            .rounded_full()
                                                                            .bg(t.accent),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(t.text_primary)
                                                                .child("Full clone"),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(10.5))
                                                        .text_color(if full_active {
                                                            t.accent
                                                        } else {
                                                            t.text_secondary
                                                        })
                                                        .truncate()
                                                        .child(modal.repo_full_name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(t.text_muted)
                                                        .child("Entire repository"),
                                                ),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_h(px(50.0))
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(10.0))
                            .bg(if t.is_dark { t.bg_hover } else { t.bg_input })
                            .border_2()
                            .border_color(if exists { t.danger } else { t.border_focused })
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(2.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .child("Destination folder"),
                            )
                            .child(
                                div()
                                    .h(px(18.0))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .font_family(mono)
                                    .overflow_hidden()
                                    .when(!modal.dest_buf.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(t.text_primary)
                                                .child(modal.dest_buf.clone()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w(px(1.5))
                                            .h(px(14.0))
                                            .when(!modal.dest_buf.is_empty(), |el| el.ml(px(1.0)))
                                            .bg(t.text_primary)
                                            .flex_shrink_0(),
                                    ),
                            ),
                    )
                    .when(exists, |el| {
                        el.child(
                            div()
                                .text_color(t.danger)
                                .child("Destination already exists — choose a different folder name."),
                        )
                    })
                    .when_some(modal.error.as_ref(), |el, err| {
                        el.child(div().text_color(t.danger).child(err.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(conflict_btn(
                                "gh-clone-cancel",
                                "Cancel",
                                t,
                                cx.listener(|this, _ev, _w, cx| {
                                    if this.github_clone_modal.as_ref().is_some_and(|m| !m.cloning) {
                                        this.github_clone_modal = None;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(
                                div()
                                    .id("gh-clone-submit")
                                    .px_3()
                                    .py_1()
                                    .rounded(px(4.0))
                                    .bg(if can_clone { t.accent } else { t.bg_badge })
                                    .text_color(if can_clone {
                                        t.on_accent
                                    } else {
                                        t.text_muted
                                    })
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .when(can_clone, |el| {
                                        el.cursor_pointer().on_click(cx.listener(
                                            |this, _ev, _w, cx| {
                                                this.submit_github_clone(cx);
                                            },
                                        ))
                                    })
                                    .child(submit_label),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// Renders the Google Drive Sign-In modal (GOA 1-click if enabled, OAuth2 PKCE + browser,
/// or direct access token paste).
pub fn render_gdrive_login_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let modal = view.gdrive_login_modal.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let busy = modal.loading || modal.waiting_browser;
    let can_oauth = !busy && !modal.client_id_buf.trim().is_empty();
    let can_token = !busy && !modal.token_buf.trim().is_empty();

    let id_active = modal.active_field == GDriveLoginField::ClientId;
    let secret_active = modal.active_field == GDriveLoginField::ClientSecret;
    let token_active = modal.active_field == GDriveLoginField::AccessToken;

    let masked_secret = "•".repeat(modal.client_secret_buf.chars().count().min(36));
    let masked_token = "•".repeat(modal.token_buf.chars().count().min(36));

    Some(
        div()
            .id("gd-login-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.close_gdrive_login_modal(cx);
                }),
            )
            .child(
                div()
                    .id("gd-login-card")
                    .w(px(470.0))
                    .p_5()
                    .rounded(px(12.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(render_mono_svg(ICON_GDRIVE_SVG, 16.0, t.text_primary))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child("Sign in to Google Drive"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("gd-login-close")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.close_gdrive_login_modal(cx);
                                    }))
                                    .child(render_mono_svg(ICON_CLOSE_SM_SVG, 12.0, t.text_muted)),
                            ),
                    )
                    .when_some(view.gdrive_goa_email.as_ref(), |el, email| {
                        el.child(
                            div()
                                .id("gd-login-goa")
                                .h(px(34.0))
                                .px_3()
                                .rounded(px(7.0))
                                .bg(t.accent)
                                .text_color(t.on_accent)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .when(!busy, |b| {
                                    b.cursor_pointer().on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.gdrive_sign_in_goa(cx);
                                    }))
                                })
                                .when(busy, |b| b.opacity(0.6))
                                .child(format!("Connect with GNOME ({email})")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_color(t.text_secondary)
                                    .child("OAuth2 PKCE (Desktop App credentials)"),
                            )
                            .child(
                                div()
                                    .id("gd-open-console")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(11.0))
                                    .text_color(t.accent)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, _w, cx| {
                                        this.open_url_external(
                                            "https://console.cloud.google.com/apis/credentials",
                                            cx,
                                        );
                                    }))
                                    .child("Google Cloud")
                                    .child(render_mono_svg(ICON_EXTERNAL_LINK_SVG, 10.0, t.accent)),
                            ),
                    )
                    .child(
                        div()
                            .id("gd-field-client-id")
                            .w_full()
                            .min_h(px(50.0))
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(10.0))
                            .bg(if t.is_dark { t.bg_hover } else { t.bg_input })
                            .border_2()
                            .border_color(if id_active { t.border_focused } else { t.border })
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _w, cx| {
                                    if let Some(m) = &mut this.gdrive_login_modal {
                                        m.active_field = GDriveLoginField::ClientId;
                                        cx.notify();
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .child("Client ID (or paste client_secret.json)"),
                            )
                            .child(
                                div()
                                    .h(px(18.0))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .font_family(mono.clone())
                                    .overflow_hidden()
                                    .when(!modal.client_id_buf.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(t.text_primary)
                                                .child(modal.client_id_buf.clone()),
                                        )
                                    })
                                    .when(id_active, |el| {
                                        el.child(
                                            div()
                                                .w(px(1.5))
                                                .h(px(14.0))
                                                .when(!modal.client_id_buf.is_empty(), |c| {
                                                    c.ml(px(1.0))
                                                })
                                                .bg(t.text_primary)
                                                .flex_shrink_0(),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("gd-field-client-secret")
                            .w_full()
                            .min_h(px(50.0))
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(10.0))
                            .bg(if t.is_dark { t.bg_hover } else { t.bg_input })
                            .border_2()
                            .border_color(if secret_active {
                                t.border_focused
                            } else {
                                t.border
                            })
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _w, cx| {
                                    if let Some(m) = &mut this.gdrive_login_modal {
                                        m.active_field = GDriveLoginField::ClientSecret;
                                        cx.notify();
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .child("Client Secret (optional)"),
                            )
                            .child(
                                div()
                                    .h(px(18.0))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .font_family(mono.clone())
                                    .overflow_hidden()
                                    .when(!masked_secret.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(t.text_primary)
                                                .child(masked_secret),
                                        )
                                    })
                                    .when(secret_active, |el| {
                                        el.child(
                                            div()
                                                .w(px(1.5))
                                                .h(px(14.0))
                                                .when(!modal.client_secret_buf.is_empty(), |c| {
                                                    c.ml(px(1.0))
                                                })
                                                .bg(t.text_primary)
                                                .flex_shrink_0(),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("gd-login-oauth-submit")
                            .h(px(34.0))
                            .rounded(px(7.0))
                            .bg(if can_oauth || modal.waiting_browser {
                                t.accent
                            } else {
                                t.bg_badge
                            })
                            .text_color(if can_oauth || modal.waiting_browser {
                                t.on_accent
                            } else {
                                t.text_muted
                            })
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_oauth, |el| {
                                el.cursor_pointer().on_click(cx.listener(|this, _ev, _w, cx| {
                                    this.gdrive_sign_in_oauth(cx);
                                }))
                            })
                            .when(modal.waiting_browser, |el| el.opacity(0.8))
                            .child(if modal.waiting_browser {
                                "Waiting for browser authorization…"
                            } else {
                                "Continue in Browser"
                            }),
                    )
                    .child(div().w_full().h(px(1.0)).bg(t.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("gd-field-token")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded(px(6.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(if token_active {
                                        t.border_focused
                                    } else {
                                        t.border
                                    })
                                    .flex()
                                    .items_center()
                                    .font_family(mono)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _ev, _w, cx| {
                                            if let Some(m) = &mut this.gdrive_login_modal {
                                                m.active_field = GDriveLoginField::AccessToken;
                                                cx.notify();
                                            }
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(if masked_token.is_empty() {
                                        div()
                                            .text_color(t.text_muted)
                                            .child("Or paste OAuth access token (ya29.…)")
                                    } else {
                                        div()
                                            .truncate()
                                            .text_color(t.text_primary)
                                            .child(masked_token)
                                    }),
                            )
                            .child(
                                div()
                                    .id("gd-login-token-submit")
                                    .px_3()
                                    .h(px(32.0))
                                    .rounded(px(6.0))
                                    .bg(if can_token { t.accent } else { t.bg_badge })
                                    .text_color(if can_token {
                                        t.on_accent
                                    } else {
                                        t.text_muted
                                    })
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .when(can_token, |el| {
                                        el.cursor_pointer().on_click(cx.listener(
                                            |this, _ev, _w, cx| {
                                                this.gdrive_sign_in_token(cx);
                                            },
                                        ))
                                    })
                                    .child("Sign In"),
                            ),
                    )
                    .when_some(modal.error.as_ref(), |el, err| {
                        el.child(div().text_color(t.danger).child(err.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(conflict_btn(
                                "gd-login-cancel",
                                "Cancel",
                                t,
                                cx.listener(|this, _ev, _w, cx| {
                                    this.close_gdrive_login_modal(cx);
                                }),
                            )),
                    ),
            )
            .into_any_element(),
    )
}

/// Target of a right-click context menu.
#[derive(Clone, Debug)]
pub enum ContextMenuTarget {
    Item {
        pane_id: PaneId,
        entry: Box<VfsEntry>,
        multi_count: usize,
    },
    Background {
        pane_id: PaneId,
        dir_uri: ScribaUri,
    },
}

/// State of the active right-click context menu.
#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub position: Point<Pixels>,
    pub target: ContextMenuTarget,
}

/// State of the Properties modal dialog.
#[derive(Clone, Debug)]
pub struct PropertiesModalState {
    pub entry: VfsEntry,
    pub mime: Option<String>,
    pub stats: Option<DirStats>,
    pub stats_loading: bool,
    pub unix_mode: Option<u32>,
    pub error: Option<String>,
}

/// Clamps a floating context menu origin inside the viewport bounds.
pub fn clamp_menu_origin(
    pos: (f32, f32),
    menu_size: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let pad = 8.0;
    let max_x = (viewport.0 - menu_size.0 - pad).max(pad);
    let max_y = (viewport.1 - menu_size.1 - pad).max(pad);
    (pos.0.clamp(pad, max_x), pos.1.clamp(pad, max_y))
}

/// Toggles a single POSIX permission bit while preserving file-type bits.
pub fn toggle_permission_bit(mode: u32, bit: u32) -> u32 {
    mode ^ (bit & 0o777)
}

fn ctx_menu_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: &'static str,
    danger: bool,
    t: Theme,
    mono: SharedString,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let label_str: SharedString = label.into();
    div()
        .id(id.into())
        .h(px(28.0))
        .px_2p5()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .cursor_pointer()
        .text_xs()
        .text_color(if danger { t.danger } else { t.text_primary })
        .hover(move |s| {
            s.bg(if danger {
                gpui::rgba(0xe06c7522).into()
            } else {
                t.bg_hover
            })
        })
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .on_click(on_click)
        .child(div().truncate().child(label_str))
        .when(!shortcut.is_empty(), |el| {
            el.child(
                div()
                    .flex_shrink_0()
                    .font_family(mono)
                    .text_size(px(10.5))
                    .text_color(t.text_muted)
                    .child(shortcut),
            )
        })
        .into_any_element()
}

fn ctx_sep(t: Theme) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .my_1()
        .bg(t.border)
        .into_any_element()
}

/// Renders the right-click context menu clamped cleanly inside the window viewport.
pub fn render_context_menu(
    view: &WorkspaceView,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let menu = view.context_menu.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let vp = window.viewport_size();
    let mut rows: Vec<AnyElement> = Vec::new();

    match &menu.target {
        ContextMenuTarget::Item {
            pane_id,
            entry,
            multi_count,
        } => {
            let pane_id = *pane_id;
            let entry = (**entry).clone();
            let is_dir = entry.is_dir_like();
            let is_local = entry.uri.is_local_file();
            let is_trash = entry.uri.scheme() == "trash";
            let is_archive = is_local && !is_dir && is_archive_filename(&entry.name);
            let is_single = *multi_count <= 1;
            let is_bookmarked = view.bookmarks.iter().any(|b| b.uri == entry.uri);

            if is_single {
                let open_entry = entry.clone();
                rows.push(ctx_menu_row(
                    "ctx-open",
                    if is_dir { "Open Folder" } else { "Open" },
                    "Enter",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.open_entry(pane_id, open_entry.clone(), cx);
                    }),
                ));
                if is_local && !is_dir {
                    let ow_uri = entry.uri.clone();
                    rows.push(ctx_menu_row(
                        "ctx-open-with",
                        "Open With…",
                        "Shift+Enter",
                        false,
                        t,
                        mono.clone(),
                        cx.listener(move |this, _ev, _w, cx| {
                            this.context_menu = None;
                            this.open_with_uri_modal(ow_uri.clone(), cx);
                        }),
                    ));
                }
                if is_local && is_dir {
                    let term_uri = entry.uri.clone();
                    rows.push(ctx_menu_row(
                        "ctx-terminal",
                        "Open in Terminal",
                        "",
                        false,
                        t,
                        mono.clone(),
                        cx.listener(move |this, _ev, _w, cx| {
                            this.context_menu = None;
                            this.open_in_terminal(term_uri.clone(), cx);
                        }),
                    ));
                }
                rows.push(ctx_sep(t));
            }

            if is_trash {
                let target_uri = entry.uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-restore",
                    "Restore from Trash",
                    "",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.services.ops.enqueue(FileOperation::RestoreFromTrash {
                            targets: vec![target_uri.clone()],
                        });
                        cx.notify();
                    }),
                ));
                rows.push(ctx_sep(t));
            }

            let cut_entry = entry.clone();
            rows.push(ctx_menu_row(
                "ctx-cut",
                "Cut",
                "Ctrl+X",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    let items = if is_single {
                        vec![cut_entry.clone()]
                    } else {
                        this.active_selected_entries()
                    };
                    this.write_clipboard_entries(scriba_core::ClipboardAction::Cut, items, cx);
                }),
            ));
            let copy_entry = entry.clone();
            rows.push(ctx_menu_row(
                "ctx-copy",
                "Copy",
                "Ctrl+C",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    let items = if is_single {
                        vec![copy_entry.clone()]
                    } else {
                        this.active_selected_entries()
                    };
                    this.write_clipboard_entries(scriba_core::ClipboardAction::Copy, items, cx);
                }),
            ));
            let copy_path_uri = entry.uri.clone();
            rows.push(ctx_menu_row(
                "ctx-copy-path",
                "Copy Path",
                "",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.copy_path_to_clipboard(&copy_path_uri, cx);
                }),
            ));

            if is_single && !is_trash {
                let ren_uri = entry.uri.clone();
                let ren_name = entry.name.clone();
                rows.push(ctx_menu_row(
                    "ctx-rename",
                    "Rename…",
                    "F2",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.input_mode =
                            InputMode::rename(ren_uri.clone(), ren_name.clone(), is_dir);
                        cx.notify();
                    }),
                ));
            }

            if is_local {
                rows.push(ctx_sep(t));
                if is_single && is_archive {
                    let arch_entry = entry.clone();
                    rows.push(ctx_menu_row(
                        "ctx-extract",
                        "Extract Here",
                        "Ctrl+E",
                        false,
                        t,
                        mono.clone(),
                        cx.listener(move |this, _ev, _w, cx| {
                            this.context_menu = None;
                            this.extract_archive_entry_public(&arch_entry, cx);
                        }),
                    ));
                }
                let zip_uri = entry.uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-compress-zip",
                    "Compress to .zip",
                    "",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        let uris = if is_single {
                            vec![zip_uri.clone()]
                        } else {
                            this.pane_state(pane_id).tab().model.selected_uris()
                        };
                        this.compress_uris(pane_id, uris, ArchiveFormat::Zip, cx);
                    }),
                ));
                let tgz_uri = entry.uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-compress-tgz",
                    "Compress to .tar.gz",
                    "",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        let uris = if is_single {
                            vec![tgz_uri.clone()]
                        } else {
                            this.pane_state(pane_id).tab().model.selected_uris()
                        };
                        this.compress_uris(pane_id, uris, ArchiveFormat::TarGz, cx);
                    }),
                ));
            }

            if is_single && is_dir && is_local {
                let bm_uri = entry.uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-bookmark",
                    if is_bookmarked {
                        "Remove Bookmark"
                    } else {
                        "Add to Bookmarks"
                    },
                    "",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.toggle_bookmark_uri(bm_uri.clone(), cx);
                    }),
                ));
            }

            rows.push(ctx_sep(t));
            if !is_trash {
                let trash_uri = entry.uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-trash",
                    "Move to Trash",
                    "Del",
                    true,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        let uris = if is_single {
                            vec![trash_uri.clone()]
                        } else {
                            this.pane_state(pane_id).tab().model.selected_uris()
                        };
                        this.trash_uris(pane_id, uris, cx);
                    }),
                ));
            }
            let del_uri = entry.uri.clone();
            rows.push(ctx_menu_row(
                "ctx-delete-perm",
                "Delete Permanently",
                "Shift+Del",
                true,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    let uris = if is_single {
                        vec![del_uri.clone()]
                    } else {
                        this.pane_state(pane_id).tab().model.selected_uris()
                    };
                    this.delete_permanent_uris(pane_id, uris, cx);
                }),
            ));

            if is_single {
                let props_entry = entry.clone();
                rows.push(ctx_sep(t));
                rows.push(ctx_menu_row(
                    "ctx-props",
                    "Properties…",
                    "Alt+Enter",
                    false,
                    t,
                    mono,
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.open_properties_for_entry(props_entry.clone(), cx);
                    }),
                ));
            }
        }
        ContextMenuTarget::Background { pane_id, dir_uri } => {
            let pane_id = *pane_id;
            let dir_uri = dir_uri.clone();
            let is_local = dir_uri.is_local_file();
            let model = &view.pane_state(pane_id).tab().model;
            let show_hidden = model.filter.show_hidden;
            let sort = model.sort;

            rows.push(ctx_menu_row(
                "ctx-bg-new-folder",
                "New Folder…",
                "Ctrl+Shift+N",
                false,
                t,
                mono.clone(),
                cx.listener(|this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.input_mode = InputMode::new_folder();
                    cx.notify();
                }),
            ));
            rows.push(ctx_menu_row(
                "ctx-bg-new-file",
                "New File…",
                "",
                false,
                t,
                mono.clone(),
                cx.listener(|this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.input_mode = InputMode::new_file();
                    cx.notify();
                }),
            ));
            rows.push(ctx_menu_row(
                "ctx-bg-paste",
                "Paste",
                "Ctrl+V",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.paste_into_pane(pane_id, cx);
                }),
            ));
            if is_local {
                let term_uri = dir_uri.clone();
                rows.push(ctx_menu_row(
                    "ctx-bg-terminal",
                    "Open in Terminal",
                    "",
                    false,
                    t,
                    mono.clone(),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        this.open_in_terminal(term_uri.clone(), cx);
                    }),
                ));
            }
            rows.push(ctx_sep(t));
            rows.push(ctx_menu_row(
                "ctx-bg-select-all",
                "Select All",
                "Ctrl+A",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.pane_state_mut(pane_id).tab_mut().model.select_all();
                    cx.notify();
                }),
            ));
            rows.push(ctx_menu_row(
                "ctx-bg-hidden",
                if show_hidden {
                    "Hide Hidden Files"
                } else {
                    "Show Hidden Files"
                },
                "Ctrl+H",
                false,
                t,
                mono.clone(),
                cx.listener(|this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.toggle_hidden_active(cx);
                }),
            ));
            rows.push(ctx_sep(t));
            rows.push(
                div()
                    .px_2p5()
                    .pt_0p5()
                    .pb_1()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("Sort By")
                    .into_any_element(),
            );
            let sort_chip = |id: &'static str,
                             label: &'static str,
                             active: bool,
                             field: SortField,
                             dir: Option<SortDirection>,
                             cx: &mut Context<WorkspaceView>|
             -> AnyElement {
                div()
                    .id(id)
                    .h(px(24.0))
                    .px_2()
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .when(active, |el| el.bg(t.bg_selected).text_color(t.text_primary))
                    .when(!active, |el| {
                        el.text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    })
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                        this.context_menu = None;
                        if let Some(d) = dir {
                            this.set_sort_spec(pane_id, field, d, cx);
                        } else {
                            this.set_sort_field(pane_id, field, cx);
                        }
                    }))
                    .child(
                        div()
                            .w(px(5.0))
                            .h(px(5.0))
                            .flex_shrink_0()
                            .rounded(px(2.5))
                            .when(active, |el| el.bg(t.accent)),
                    )
                    .child(div().truncate().child(label))
                    .into_any_element()
            };
            rows.push(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_0p5()
                    .px_1()
                    .pb_1()
                    .child(sort_chip(
                        "ctx-sort-az",
                        "A–Z",
                        sort.field == SortField::Name && sort.direction == SortDirection::Ascending,
                        SortField::Name,
                        Some(SortDirection::Ascending),
                        cx,
                    ))
                    .child(sort_chip(
                        "ctx-sort-za",
                        "Z–A",
                        sort.field == SortField::Name
                            && sort.direction == SortDirection::Descending,
                        SortField::Name,
                        Some(SortDirection::Descending),
                        cx,
                    ))
                    .child(sort_chip(
                        "ctx-sort-last-mod",
                        "Last Mod",
                        sort.field == SortField::Modified
                            && sort.direction == SortDirection::Descending,
                        SortField::Modified,
                        Some(SortDirection::Descending),
                        cx,
                    ))
                    .child(sort_chip(
                        "ctx-sort-first-mod",
                        "First Mod",
                        sort.field == SortField::Modified
                            && sort.direction == SortDirection::Ascending,
                        SortField::Modified,
                        Some(SortDirection::Ascending),
                        cx,
                    ))
                    .child(sort_chip(
                        "ctx-sort-size",
                        "Size",
                        sort.field == SortField::Size,
                        SortField::Size,
                        None,
                        cx,
                    ))
                    .child(sort_chip(
                        "ctx-sort-type",
                        "Type",
                        sort.field == SortField::Kind,
                        SortField::Kind,
                        None,
                        cx,
                    ))
                    .into_any_element(),
            );
            rows.push(ctx_menu_row(
                "ctx-sort-folders-first",
                "Folders Before Files",
                if sort.directories_first { "✓" } else { "" },
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.toggle_directories_first(pane_id, cx);
                }),
            ));
            rows.push(ctx_sep(t));
            rows.push(ctx_menu_row(
                "ctx-bg-refresh",
                "Refresh",
                "F5",
                false,
                t,
                mono.clone(),
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.refresh_pane(pane_id, cx);
                }),
            ));
            rows.push(ctx_sep(t));
            let props_uri = dir_uri.clone();
            rows.push(ctx_menu_row(
                "ctx-bg-props",
                "Properties…",
                "",
                false,
                t,
                mono,
                cx.listener(move |this, _ev, _w, cx| {
                    this.context_menu = None;
                    this.open_properties_for_uri(props_uri.clone(), cx);
                }),
            ));
        }
    }

    let extra_h = if matches!(menu.target, ContextMenuTarget::Background { .. }) {
        96.0
    } else {
        0.0
    };
    let est_h = (rows.len() as f32 * 26.0 + 18.0 + extra_h).min(540.0);
    let menu_w = 232.0;
    let (mx, my) = clamp_menu_origin(
        (f32::from(menu.position.x), f32::from(menu.position.y)),
        (menu_w, est_h),
        (f32::from(vp.width), f32::from(vp.height)),
    );

    Some(
        div()
            .id("ctx-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _ev, _w, cx| {
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("ctx-menu-card")
                    .absolute()
                    .left(px(mx))
                    .top(px(my))
                    .w(px(menu_w))
                    .p_1p5()
                    .rounded(px(10.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .children(rows),
            )
            .into_any_element(),
    )
}

/// Renders the file/folder Properties modal with live `dir_stats` and interactive `chmod` toggles.
pub fn render_properties_modal(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let modal = view.properties_modal.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let entry = &modal.entry;
    let is_dir = entry.is_dir_like();
    let is_local = entry.uri.is_local_file();
    let icon_path = if is_dir {
        None
    } else {
        view.services
            .interop
            .resolve_file_icon_path(&entry.name, modal.mime.as_deref().or(entry.mime_type.as_deref()))
    };
    let thumb_path = view.thumbnail_cache.get(&entry.uri).cloned();
    let icon_el = render_entry_icon(entry, thumb_path, icon_path, true, (48.0, 48.0), 40.0, t);

    let size_text = if is_dir {
        if modal.stats_loading {
            "Calculating…".into()
        } else if let Some(s) = modal.stats {
            let cap = if s.truncated { "+" } else { "" };
            format!(
                "{} ({}{} files, {} folders)",
                format_size(s.total_bytes, false),
                s.file_count,
                cap,
                s.dir_count
            )
        } else {
            "—".into()
        }
    } else {
        format!("{} ({} bytes)", format_size(entry.size, false), entry.size)
    };

    let full_path = entry.uri.display_path();
    let mime_text = modal
        .mime
        .clone()
        .or_else(|| entry.mime_type.clone())
        .unwrap_or_else(|| if is_dir { "inode/directory".into() } else { "Unknown".into() });
    let mod_text = format_modified(entry.modified);
    let created_text = format_modified(entry.created);

    let perm_section = modal.unix_mode.filter(|_| is_local).map(|mode| {
        let oct = format!("{:03o}", mode & 0o777);
        let sym = format_unix_mode(Some(mode));
        let is_exec = (mode & 0o111) != 0;
        let groups: [(&'static str, [(u32, &'static str); 3]); 3] = [
            ("Owner", [(0o400, "R"), (0o200, "W"), (0o100, "X")]),
            ("Group", [(0o040, "R"), (0o020, "W"), (0o010, "X")]),
            ("Others", [(0o004, "R"), (0o002, "W"), (0o001, "X")]),
        ];

        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("Permissions"),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(format!("{sym}  ({oct})")),
                    ),
            )
            .children(groups.into_iter().map(|(label, bits)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().text_color(t.text_secondary).child(label))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(bits.into_iter().map(|(bit, ch)| {
                                let on = (mode & bit) != 0;
                                div()
                                    .id(SharedString::from(format!("perm-{bit:o}")))
                                    .w(px(26.0))
                                    .h(px(22.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(if on { t.accent } else { t.border })
                                    .bg(if on { t.bg_selected } else { t.bg_input })
                                    .text_color(if on { t.text_primary } else { t.text_muted })
                                    .font_family(mono.clone())
                                    .text_size(px(10.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                                        this.update_properties_permission_bit(bit, cx);
                                    }))
                                    .child(ch)
                            })),
                    )
            }))
            .when(!is_dir, |el| {
                el.child(
                    div()
                        .id("perm-exec-toggle")
                        .mt_1()
                        .h(px(28.0))
                        .px_2p5()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if is_exec { t.accent } else { t.border })
                        .bg(if is_exec { t.bg_selected } else { t.bg_input })
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_xs()
                        .on_click(cx.listener(move |this, _ev, _w, cx| {
                            this.toggle_properties_executable(cx);
                        }))
                        .child("Allow executing file as program")
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(if is_exec { t.accent } else { t.text_muted })
                                .child(if is_exec { "ON" } else { "OFF" }),
                        ),
                )
            })
    });

    let copy_uri = entry.uri.clone();
    Some(
        div()
            .id("props-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000066))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.properties_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("props-card")
                    .w(px(440.0))
                    .p_5()
                    .rounded(px(12.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(icon_el)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(entry.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(mime_text),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .pt_2()
                            .border_t_1()
                            .border_color(t.border)
                            .child(prop_row("Size", size_text, t, mono.clone()))
                            .child(prop_row("Modified", mod_text, t, mono.clone()))
                            .child(prop_row("Created", created_text, t, mono.clone()))
                            .when_some(entry.symlink_target.as_ref(), |el, target| {
                                el.child(prop_row("Link Target", target.clone(), t, mono.clone()))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(div().text_color(t.text_secondary).child("Location"))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_right()
                                            .font_family(mono.clone())
                                            .text_color(t.text_primary)
                                            .child(full_path),
                                    )
                                    .child(
                                        div()
                                            .id("props-copy-path")
                                            .px_2()
                                            .h(px(22.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(t.border)
                                            .bg(t.bg_input)
                                            .text_color(t.text_secondary)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                            .on_click(cx.listener(move |this, _ev, _w, cx| {
                                                this.copy_path_to_clipboard(&copy_uri, cx);
                                            }))
                                            .child("Copy"),
                                    ),
                            ),
                    )
                    .when_some(perm_section, |el, s| el.child(s))
                    .when_some(modal.error.as_ref(), |el, err| {
                        el.child(div().text_xs().text_color(t.danger).child(err.clone()))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .pt_1()
                            .child(conflict_btn(
                                "props-close",
                                "Close",
                                t,
                                cx.listener(|this, _ev, _w, cx| {
                                    this.properties_modal = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .into_any_element(),
    )
}

fn prop_row(label: &'static str, value: String, t: Theme, mono: SharedString) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .text_xs()
        .child(div().text_color(t.text_secondary).child(label))
        .child(
            div()
                .truncate()
                .font_family(mono)
                .text_color(t.text_primary)
                .child(value),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_context_menu_within_viewport() {
        assert_eq!(
            clamp_menu_origin((1200.0, 760.0), (232.0, 320.0), (1280.0, 800.0)),
            (1040.0, 472.0)
        );
        assert_eq!(
            clamp_menu_origin((-10.0, -5.0), (232.0, 320.0), (1280.0, 800.0)),
            (8.0, 8.0)
        );
    }

    #[test]
    fn toggles_unix_permission_bits_safely() {
        let mode = 0o100644;
        assert_eq!(toggle_permission_bit(mode, 0o100), 0o100744);
        assert_eq!(toggle_permission_bit(0o100744, 0o100), 0o100644);
        // Preserves file-type bits outside 0o777
        assert_eq!(toggle_permission_bit(mode, 0o177777) & !0o777, 0o100000);
    }
}
