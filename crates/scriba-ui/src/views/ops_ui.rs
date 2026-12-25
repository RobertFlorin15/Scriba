use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use scriba_core::{ConflictResolution, OpState};

use crate::format::format_size;
use crate::views::workspace_view::WorkspaceView;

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
