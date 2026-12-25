use std::path::PathBuf;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, img, px};
use scriba_core::ScribaUri;

use crate::format::{format_modified, format_size, format_unix_mode};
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
pub fn render_preview_pane(view: &WorkspaceView) -> Option<AnyElement> {
    if !view.preview_visible {
        return None;
    }
    let t = view.theme;
    let entry = view.active_pane_state().tab().model.selected_entry()?;

    let body: AnyElement = match view.preview_state.as_ref().filter(|p| p.uri == entry.uri) {
        Some(ps) => match &ps.content {
            PreviewContent::Image(path) => div()
                .flex()
                .items_center()
                .justify_center()
                .p_2()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .child(img(path.clone()).max_w(px(250.0)).max_h(px(220.0)))
                .into_any_element(),
            PreviewContent::Text(text) => div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .p_2()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .font_family("monospace")
                .text_xs()
                .text_color(t.text_secondary)
                .child(text.clone())
                .into_any_element(),
            PreviewContent::Binary => div()
                .p_3()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .text_xs()
                .text_color(t.text_muted)
                .child("Binary file — press Enter to open with default app")
                .into_any_element(),
            PreviewContent::Directory => div()
                .p_3()
                .bg(t.bg_input)
                .rounded(px(4.0))
                .text_xs()
                .text_color(t.text_muted)
                .child("Directory — press Enter / l to open")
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
                    .font_family("monospace")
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
