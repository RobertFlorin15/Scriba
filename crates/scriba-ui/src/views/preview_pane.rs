use std::path::PathBuf;

use gpui::{
    AnyElement, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};
use scriba_core::ScribaUri;

use crate::format::{format_modified, format_size, format_unix_mode};
use crate::icons::render_entry_icon;
use crate::state::ViewMode;
use crate::theme::PREVIEW_WIDTH_PX;
use crate::views::workspace_view::WorkspaceView;

/// Loaded quick-preview content for the currently selected file.
#[derive(Clone, Debug)]
pub enum PreviewContent {
    Image(PathBuf),
    Text(String),
    Binary,
    Directory,
}

#[derive(Clone, Debug)]
pub struct PreviewState {
    pub uri: ScribaUri,
    pub mime: Option<String>,
    pub content: PreviewContent,
}

/// Renders the optional right-side Quick-Preview Pane (`F4`).
/// Keeps a stable width placeholder when nothing is selected to avoid layout reflow jitter.
pub fn render_preview_pane(view: &WorkspaceView) -> Option<AnyElement> {
    if !view.preview_visible {
        return None;
    }
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let tab = view.active_pane_state().tab();
    let selected_entry = if tab.view_mode == ViewMode::Graph {
        tab.graph
            .selected
            .and_then(|idx| tab.graph.nodes.get(idx))
            .map(|n| &n.entry)
    } else {
        tab.model.selected_entry()
    };

    let Some(entry) = selected_entry else {
        return Some(
            div()
                .w(px(PREVIEW_WIDTH_PX))
                .flex_shrink_0()
                .h_full()
                .bg(t.bg_panel)
                .border_l_1()
                .border_color(t.border)
                .p_3()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(t.text_muted)
                .child("Select a file to preview")
                .into_any_element(),
        );
    };

    let body: AnyElement = match view.preview_state.as_ref().filter(|p| p.uri == entry.uri) {
        Some(ps) => match &ps.content {
            PreviewContent::Image(path) => div()
                .flex()
                .items_center()
                .justify_center()
                .p_2()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .child(
                    img(path.clone())
                        .max_w(px(250.0))
                        .max_h(px(220.0))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            PreviewContent::Text(text) => div()
                .id("preview-text-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .font_family(mono.clone())
                .text_xs()
                .text_color(t.text_secondary)
                .child(text.clone())
                .into_any_element(),
            PreviewContent::Binary => {
                let icon_path = view
                    .services
                    .interop
                    .resolve_file_icon_path(&entry.name, ps.mime.as_deref());
                let thumb_path = view.thumbnail_cache.get(&entry.uri).cloned();
                div()
                    .p_4()
                    .bg(t.bg_input)
                    .rounded(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child(render_entry_icon(
                        entry,
                        thumb_path,
                        icon_path,
                        true,
                        (80.0, 64.0),
                        64.0,
                        t,
                    ))
                    .child("Press Enter to open with default app")
                    .into_any_element()
            }
            PreviewContent::Directory => div()
                .p_4()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(t.text_muted)
                .child(render_entry_icon(entry, None, None, true, (80.0, 64.0), 64.0, t))
                .child("Directory — press Enter to open")
                .into_any_element(),
        },
        None => div()
            .p_3()
            .text_xs()
            .text_color(t.text_muted)
            .child("Loading preview…")
            .into_any_element(),
    };

    let mime_label = view
        .preview_state
        .as_ref()
        .filter(|p| p.uri == entry.uri)
        .and_then(|p| p.mime.clone())
        .unwrap_or_else(|| "—".into());

    Some(
        div()
            .w(px(PREVIEW_WIDTH_PX))
            .flex_shrink_0()
            .h_full()
            .bg(t.bg_panel)
            .border_l_1()
            .border_color(t.border)
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_hidden()
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .truncate()
                    .child(entry.name.clone()),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .font_family(mono)
                    .child(meta_row("MIME", mime_label, t))
                    .child(meta_row(
                        "Size",
                        format_size(entry.size, entry.is_dir_like()),
                        t,
                    ))
                    .child(meta_row("Modified", format_modified(entry.modified), t))
                    .child(meta_row("Mode", format_unix_mode(entry.unix_mode), t)),
            )
            .into_any_element(),
    )
}

fn meta_row(label: &'static str, value: String, t: crate::theme::Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().text_color(t.text_muted).child(label))
        .child(div().truncate().text_color(t.text_secondary).child(value))
}
