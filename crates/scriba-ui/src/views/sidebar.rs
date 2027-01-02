use std::collections::HashSet;

use gpui::{
    AnyElement, Context, ExternalPaths, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use scriba_core::ScribaUri;

use crate::icons::{
    ICON_DRIVE_SVG, ICON_EJECT_SVG, ICON_GDRIVE_SVG, ICON_GITHUB_SVG, ICON_HOME_SVG,
    ICON_LOCK_SVG, ICON_NETWORK_SVG, ICON_RECENT_SVG, ICON_TRASH_SVG, render_mono_svg,
    render_sidebar_folder_icon,
};
use crate::theme::SIDEBAR_WIDTH_PX;
use crate::views::pane_view::DraggedEntries;
use crate::views::workspace_view::WorkspaceView;

/// Clean, deduplicated sidebar separated by crisp 1px dividers.
///
/// Group 1: Home, Recent, Network, Trash.
/// Group 2: GTK bookmarks (or XDG user dirs fallback), deduplicated against Group 1.
/// Group 3: Data volumes, removable drives, LUKS, and GVfs mounts (hidden when empty).
pub fn render_sidebar(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let t = view.theme;
    let active_uri = view.active_pane_state().tab().uri.clone();
    let mut seen = HashSet::new();

    // ---- Group 1: Core Places ----
    let mut group_core = div().flex().flex_col().gap_0p5();
    let is_picker = view.file_chooser.is_some();
    let core_entries: Vec<(&'static str, ScribaUri, &'static [u8], bool)> = [
        ("Home", Some(view.user_dirs.home.clone()), ICON_HOME_SVG, false),
        ("Recent", (!is_picker).then(|| ScribaUri::parse("recent:///").ok()).flatten(), ICON_RECENT_SVG, true),
        ("Network", (!is_picker).then(|| ScribaUri::parse("network:///").ok()).flatten(), ICON_NETWORK_SVG, true),
        ("Trash", (!is_picker).then(|| ScribaUri::parse("trash:///").ok()).flatten(), ICON_TRASH_SVG, true),
    ]
    .into_iter()
    .filter_map(|(label, uri, icon, scheme_match)| Some((label, uri?, icon, scheme_match)))
    .collect();

    for (idx, (label, uri, icon_svg, scheme_match)) in core_entries.into_iter().enumerate() {
        let is_active = if scheme_match {
            active_uri.scheme() == uri.scheme()
        } else {
            active_uri == uri
        };
        seen.insert(uri.clone());
        let icon_color = if is_active { t.text_primary } else { t.text_secondary };
        group_core = group_core.child(sidebar_row(
            SharedString::from(format!("core-{idx}")),
            label.to_string(),
            uri,
            is_active,
            render_mono_svg(icon_svg, 15.0, icon_color),
            t,
            cx,
        ));
    }

    // ---- Group 2: Bookmarks / XDG Folders (deduplicated) ----
    let mut folder_items: Vec<(String, ScribaUri)> = Vec::new();
    if !view.bookmarks.is_empty() {
        for bm in &view.bookmarks {
            if is_picker && !bm.uri.is_local_file() {
                continue;
            }
            if seen.insert(bm.uri.clone()) {
                folder_items.push((bm.label.clone(), bm.uri.clone()));
            }
        }
    } else {
        for (label, uri) in view.user_dirs.sidebar_places() {
            if label == "Desktop" {
                continue;
            }
            if seen.insert(uri.clone()) {
                folder_items.push((label.to_string(), uri));
            }
        }
    }

    let mut group_folders = div().flex().flex_col().gap_0p5();
    for (idx, (label, uri)) in folder_items.into_iter().enumerate() {
        let is_active = active_uri == uri;
        let icon_color = if is_active { t.text_primary } else { t.text_secondary };
        let icon_el = render_sidebar_folder_icon(&uri, &view.user_dirs, is_active, icon_color);
        group_folders = group_folders.child(sidebar_row(
            SharedString::from(format!("bm-{idx}")),
            label,
            uri,
            is_active,
            icon_el,
            t,
            cx,
        ));
    }

    // ---- Group 3: Volumes & Removable Drives (hidden when empty) ----
    let mut group_volumes = div().flex().flex_col().gap_0p5();
    for (idx, vol) in view.volumes.iter().enumerate() {
        let vol_id = vol.id.clone();
        let vol_id_eject = vol.id.clone();
        let mount_uri = vol.mount_uri.clone();
        let is_locked = vol.is_locked;
        let can_eject = vol.can_eject;
        let show_eject_btn = vol.is_mounted && (can_eject || vol.id.starts_with("udisks2:"));
        let is_active = mount_uri.as_ref().is_some_and(|u| u == &active_uri);
        let label = vol.label.clone();
        let drop_mount_uri = mount_uri.clone();
        let hl = t.border_focused;
        let bg_hl = t.bg_selected;
        let icon_color = if is_locked {
            t.warning
        } else if is_active {
            t.text_primary
        } else {
            t.text_secondary
        };
        let icon_svg = if is_locked {
            ICON_LOCK_SVG
        } else {
            ICON_DRIVE_SVG
        };

        group_volumes = group_volumes.child(
            div()
                .id(SharedString::from(format!("dev-{idx}")))
                .mx_2()
                .px_2p5()
                .h(px(30.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .cursor_pointer()
                .text_xs()
                .when(is_active, |el| {
                    el.bg(t.bg_selected).text_color(t.text_primary)
                })
                .when(!is_active, |el| {
                    el.text_color(t.text_secondary)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .when(!is_locked, |el| {
                    let drop_vol_id = vol_id.clone();
                    let ext_target_uri = drop_mount_uri.clone();
                    el.drag_over::<DraggedEntries>(move |style, _drag, _w, _cx| {
                        style.bg(bg_hl).border_1().border_color(hl)
                    })
                    .on_drop(cx.listener(move |this, drag: &DraggedEntries, window, cx| {
                        if let Some(target_uri) = drop_mount_uri.clone() {
                            this.handle_internal_drop(
                                drag,
                                target_uri,
                                window.modifiers().control,
                                window.modifiers().shift,
                                cx,
                            );
                        } else {
                            this.handle_drop_on_unmounted_volume(
                                drag,
                                drop_vol_id.clone(),
                                window.modifiers().control,
                                window.modifiers().shift,
                                cx,
                            );
                        }
                    }))
                    .when_some(ext_target_uri, |el, target_uri| {
                        el.on_drop(cx.listener(move |this, paths: &ExternalPaths, _w, cx| {
                            this.handle_external_drop(paths, target_uri.clone(), cx);
                        }))
                    })
                })
                .on_click(cx.listener(move |this, _ev, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    if let Some(uri) = mount_uri.clone() {
                        let pane = this.active_pane;
                        this.navigate_pane(pane, uri, true, cx);
                    } else if is_locked {
                        this.prompt_luks_unlock(vol_id.clone(), label.clone(), cx);
                    } else {
                        this.mount_and_open_volume(vol_id.clone(), cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .min_w_0()
                        .child(render_mono_svg(icon_svg, 15.0, icon_color))
                        .child(div().truncate().child(vol.label.clone())),
                )
                .when(show_eject_btn, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("eject-{idx}")))
                            .p_1()
                            .rounded(px(4.0))
                            .hover(|s| s.bg(t.bg_badge))
                            .on_click(cx.listener(move |this, _ev, _w, cx| {
                                if can_eject {
                                    this.eject_volume(vol_id_eject.clone(), cx);
                                } else {
                                    this.unmount_volume(vol_id_eject.clone(), cx);
                                }
                                cx.stop_propagation();
                            }))
                            .child(render_mono_svg(ICON_EJECT_SVG, 12.0, t.text_muted)),
                    )
                }),
        );
    }

    let github_active = active_uri.scheme() == "github";
    let github_icon_color = if github_active {
        t.text_primary
    } else {
        t.text_secondary
    };
    let github_user = view.github_status.username().map(|u| format!("@{u}"));
    let gdrive_active = active_uri.scheme() == "gdrive";
    let gdrive_icon_color = if gdrive_active {
        t.text_primary
    } else {
        t.text_secondary
    };
    let gdrive_user = view
        .gdrive_status
        .username()
        .map(|u| u.split('@').next().unwrap_or(u).to_string());
    let group_cloud = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .id("cloud-github")
                .mx_2()
                .px_2p5()
                .h(px(30.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .cursor_pointer()
                .text_xs()
                .when(github_active, |el| {
                    el.bg(t.bg_selected).text_color(t.text_primary)
                })
                .when(!github_active, |el| {
                    el.text_color(t.text_secondary)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .on_click(cx.listener(|this, _ev, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.open_github(cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .min_w_0()
                        .child(render_mono_svg(ICON_GITHUB_SVG, 15.0, github_icon_color))
                        .child(div().truncate().child("GitHub")),
                )
                .when_some(github_user, |el, handle| {
                    el.child(
                        div()
                            .max_w(px(88.0))
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(handle),
                    )
                }),
        )
        .child(
            div()
                .id("cloud-gdrive")
                .mx_2()
                .px_2p5()
                .h(px(30.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .cursor_pointer()
                .text_xs()
                .when(gdrive_active, |el| {
                    el.bg(t.bg_selected).text_color(t.text_primary)
                })
                .when(!gdrive_active, |el| {
                    el.text_color(t.text_secondary)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .on_click(cx.listener(|this, _ev, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.open_gdrive(cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .min_w_0()
                        .child(render_mono_svg(ICON_GDRIVE_SVG, 15.0, gdrive_icon_color))
                        .child(div().truncate().child("Google Drive")),
                )
                .when_some(gdrive_user, |el, handle| {
                    el.child(
                        div()
                            .max_w(px(88.0))
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(handle),
                    )
                }),
        );

    let has_folders = !view.bookmarks.is_empty() || view.user_dirs.sidebar_places().len() > 1;
    let has_volumes = !view.volumes.is_empty();

    div()
        .w(px(SIDEBAR_WIDTH_PX))
        .flex_shrink_0()
        .h_full()
        .bg(t.bg_panel)
        .border_r_1()
        .border_color(t.border)
        .flex()
        .flex_col()
        .py_2()
        .overflow_hidden()
        .child(group_core)
        .when(has_folders, |el| {
            el.child(sidebar_divider(t.border))
                .child(group_folders)
        })
        .when(!is_picker, |el| {
            el.child(sidebar_divider(t.border)).child(group_cloud)
        })
        .when(has_volumes, |el| {
            el.child(sidebar_divider(t.border))
                .child(group_volumes)
        })
        .into_any_element()
}

fn sidebar_divider(color: gpui::Hsla) -> impl IntoElement {
    div()
        .mx_3()
        .my_2()
        .h(px(1.0))
        .flex_shrink_0()
        .bg(color)
}

fn sidebar_row(
    id: SharedString,
    label: String,
    uri: ScribaUri,
    is_active: bool,
    icon_el: AnyElement,
    t: crate::theme::Theme,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let drop_uri = (uri.is_local_file() || uri.scheme() == "trash").then(|| uri.clone());
    let hl = t.border_focused;
    let bg_hl = t.bg_selected;
    div()
        .id(id)
        .mx_2()
        .px_2p5()
        .h(px(30.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap_2p5()
        .cursor_pointer()
        .text_xs()
        .when(is_active, |el| {
            el.bg(t.bg_selected).text_color(t.text_primary)
        })
        .when(!is_active, |el| {
            el.text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
        })
        .when_some(drop_uri, |el, target_uri| {
            let ext_uri = target_uri.clone();
            el.drag_over::<DraggedEntries>(move |style, _drag, _w, _cx| {
                style.bg(bg_hl).border_1().border_color(hl)
            })
            .on_drop(cx.listener(move |this, drag: &DraggedEntries, window, cx| {
                this.handle_internal_drop(
                    drag,
                    target_uri.clone(),
                    window.modifiers().control,
                    window.modifiers().shift,
                    cx,
                );
            }))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _w, cx| {
                this.handle_external_drop(paths, ext_uri.clone(), cx);
            }))
        })
        .on_click(cx.listener(move |this, _ev, window, cx| {
            window.focus(&this.focus_handle, cx);
            let pane = this.active_pane;
            this.navigate_pane(pane, uri.clone(), true, cx);
        }))
        .child(icon_el)
        .child(div().truncate().child(label))
}
