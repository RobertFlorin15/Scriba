use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use scriba_core::{ConflictResolution, OpState};

use crate::format::format_size;
use crate::icons::{
    ICON_CLOSE_SM_SVG, ICON_EXTERNAL_LINK_SVG, ICON_GDRIVE_SVG, ICON_GITHUB_SVG, render_mono_svg,
};
use crate::state::InputMode;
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
                                    .map(|n| format!("copy-{n}"))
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

/// Renders a clean GNOME/Nautilus-style popup dialog for New Folder and Rename.
pub fn render_name_dialog(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let (title, field_label, confirm_label, buffer, current_name) = match &view.input_mode {
        InputMode::NewFolder { buffer } => (
            "New Folder",
            "Folder Name",
            "Create",
            buffer.as_str(),
            None,
        ),
        InputMode::Rename { target, buffer } => (
            "Rename",
            "Name",
            "Rename",
            buffer.as_str(),
            target.file_name(),
        ),
        _ => return None,
    };

    let t = view.theme;
    let trimmed = buffer.trim();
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
                                            .overflow_hidden()
                                            .when(!buffer.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_sm()
                                                        .text_color(t.text_primary)
                                                        .child(buffer.to_string()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .w(px(1.5))
                                                    .h(px(16.0))
                                                    .when(!buffer.is_empty(), |el| el.ml(px(1.0)))
                                                    .bg(t.text_primary)
                                                    .flex_shrink_0(),
                                            ),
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

/// Renders a floating Nautilus-style auto-dismissing toast pill at the bottom of the pane.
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
