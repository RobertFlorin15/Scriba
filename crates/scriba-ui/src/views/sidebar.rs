use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use scriba_core::{ScribaUri, VolumeKind};

use crate::theme::SIDEBAR_WIDTH_PX;
use crate::views::workspace_view::WorkspaceView;

/// Renders the collapsible Zed-style sidebar (XDG Places, Trash, GTK Bookmarks, Devices).
pub fn render_sidebar(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let t = view.theme;
    let active_uri = view.active_pane_state().tab().uri.clone();
    let places = view.user_dirs.sidebar_places();

    let mut places_section = div().flex().flex_col().gap_0p5();
    places_section = places_section.child(section_header("PLACES", t.text_muted));
    for (idx, (label, uri)) in places.into_iter().enumerate() {
        let is_active = uri == active_uri;
        places_section = places_section.child(sidebar_row(
            SharedString::from(format!("place-{idx}")),
            label.to_string(),
            uri,
            is_active,
            t,
            cx,
        ));
    }
    if let Ok(trash_uri) = ScribaUri::parse("trash:///") {
        let is_active = active_uri.scheme() == "trash";
        places_section = places_section.child(sidebar_row(
            "place-trash".into(),
            "Trash".into(),
            trash_uri,
            is_active,
            t,
            cx,
        ));
    }

    let mut bookmarks_section = div().flex().flex_col().gap_0p5().mt_3();
    bookmarks_section = bookmarks_section.child(section_header("BOOKMARKS", t.text_muted));
    if view.bookmarks.is_empty() {
        bookmarks_section = bookmarks_section.child(
            div()
                .px_2p5()
                .py_1()
                .text_xs()
                .text_color(t.text_muted)
                .child("No GTK bookmarks"),
        );
    } else {
        for (idx, bm) in view.bookmarks.iter().enumerate() {
            let is_active = bm.uri == active_uri;
            bookmarks_section = bookmarks_section.child(sidebar_row(
                SharedString::from(format!("bm-{idx}")),
                bm.label.clone(),
                bm.uri.clone(),
                is_active,
                t,
                cx,
            ));
        }
    }

    let mut devices_section = div().flex().flex_col().gap_0p5().mt_3();
    devices_section = devices_section.child(section_header("DEVICES", t.text_muted));
    if view.volumes.is_empty() {
        devices_section = devices_section.child(
            div()
                .px_2p5()
                .py_1()
                .text_xs()
                .text_color(t.text_muted)
                .child("No removable devices"),
        );
    } else {
        for (idx, vol) in view.volumes.iter().enumerate() {
            let vol_id = vol.id.clone();
            let vol_id_eject = vol.id.clone();
            let mount_uri = vol.mount_uri.clone();
            let is_locked = vol.is_locked;
            let is_active = mount_uri.as_ref().is_some_and(|u| u == &active_uri);
            let badge = match vol.kind {
                VolumeKind::EncryptedLuks => "LUKS",
                VolumeKind::RemovableDrive => "USB",
                VolumeKind::PhoneMtp => "MTP",
                VolumeKind::NetworkShare => "NET",
                VolumeKind::CloudAccount => "CLD",
                VolumeKind::OpticalDrive => "OPT",
                VolumeKind::InternalPartition | VolumeKind::Other => "DRV",
            };
            let label = vol.label.clone();
            let can_eject = vol.can_eject && vol.is_mounted;

            devices_section = devices_section.child(
                div()
                    .id(SharedString::from(format!("dev-{idx}")))
                    .mx_1()
                    .px_2()
                    .h(px(26.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .when(is_active, |el| {
                        el.bg(t.bg_selected).text_color(t.text_primary)
                    })
                    .when(!is_active, |el| {
                        el.text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    })
                    .on_click(cx.listener(move |this, _ev, _w, cx| {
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
                            .gap_1p5()
                            .min_w_0()
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(2.0))
                                    .bg(t.bg_badge)
                                    .font_family("monospace")
                                    .text_color(if is_locked { t.warning } else { t.accent })
                                    .child(badge),
                            )
                            .child(div().truncate().child(vol.label.clone())),
                    )
                    .when(can_eject, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("eject-{idx}")))
                                .px_1()
                                .rounded(px(2.0))
                                .text_color(t.text_muted)
                                .hover(|s| s.bg(t.bg_badge).text_color(t.danger))
                                .on_click(cx.listener(move |this, _ev, _w, cx| {
                                    this.eject_volume(vol_id_eject.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child("^"),
                        )
                    }),
            );
        }
    }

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
        .child(places_section)
        .child(bookmarks_section)
        .child(devices_section)
        .into_any_element()
}

fn section_header(title: &'static str, color: gpui::Hsla) -> impl IntoElement {
    div()
        .px_2p5()
        .pb_1()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color)
        .child(title)
}

fn sidebar_row(
    id: SharedString,
    label: String,
    uri: ScribaUri,
    is_active: bool,
    t: crate::theme::Theme,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    div()
        .id(id)
        .mx_1()
        .px_2()
        .h(px(25.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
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
        .on_click(cx.listener(move |this, _ev, _window, cx| {
            let pane = this.active_pane;
            this.navigate_pane(pane, uri.clone(), true, cx);
        }))
        .child(
            div()
                .w(px(4.0))
                .h(px(4.0))
                .rounded_full()
                .bg(if is_active { t.accent } else { t.text_muted }),
        )
        .child(div().truncate().child(label))
}
