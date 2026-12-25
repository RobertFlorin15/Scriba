use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use scriba_core::ScribaUri;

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

    let devices_section = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .mt_3()
        .child(section_header("DEVICES", t.text_muted))
        .child(
            div()
                .px_2p5()
                .py_1()
                .text_xs()
                .text_color(t.text_muted)
                .child("UDisks2 / GVfs (Phase 3)"),
        );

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
