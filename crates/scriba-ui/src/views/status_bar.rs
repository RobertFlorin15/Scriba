use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px};

use crate::format::{format_size, format_unix_mode};
use crate::state::{ViewMode, sort_spec_label};
use crate::theme::STATUS_BAR_HEIGHT_PX;
use crate::views::workspace_view::WorkspaceView;

/// Renders the compact bottom status bar with counts, selection info, and hints.
pub fn render_status_bar(view: &WorkspaceView) -> AnyElement {
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let tab = view.active_pane_state().tab();
    let total = tab.model.entries.len();
    let visible = tab.model.visible_indices.len();

    let is_graph = tab.view_mode == ViewMode::Graph;
    let is_filtering = !tab.model.filter.query.trim().is_empty();
    let count_text = if is_graph {
        if tab.graph.loading {
            "Scanning graph…".to_string()
        } else {
            let n = tab.graph.nodes.len();
            let e = tab.graph.edges.len();
            if tab.graph.truncated {
                format!("{n}+ nodes · {e} edges")
            } else {
                format!("{n} nodes · {e} edges")
            }
        }
    } else if tab.model.loading {
        format!("Loading… {visible} items")
    } else if is_filtering {
        if tab.model.searching {
            format!("Searching… {visible} matches")
        } else {
            format!("{visible} matches")
        }
    } else if visible != total {
        format!("{visible} / {total} items")
    } else {
        format!("{total} items")
    };

    let selection_text = if let Some(msg) = &view.status_message {
        msg.clone()
    } else if is_graph {
        if let Some(node) = tab.graph.selected.and_then(|i| tab.graph.nodes.get(i)) {
            let display_name = if let (Some(root_path), Some(entry_path)) =
                (tab.uri.to_local_path(), node.entry.uri.to_local_path())
                && let Ok(rel) = entry_path.strip_prefix(&root_path)
                && !rel.as_os_str().is_empty()
            {
                rel.to_string_lossy().into_owned()
            } else {
                node.entry.name.clone()
            };
            let mut text = format!(
                "{}  {}",
                display_name,
                format_size(node.entry.size, node.is_dir),
            );
            if node.entry.unix_mode.is_some() {
                text.push_str("  ");
                text.push_str(&format_unix_mode(node.entry.unix_mode));
            }
            text
        } else {
            format!("{}%", (tab.graph.zoom * 100.0).round() as i32)
        }
    } else if tab.model.selected_rows.len() > 1 {
        format!("{} items selected", tab.model.selected_rows.len())
    } else if let Some(entry) = tab.model.selected_entry() {
        let display_name = if let (Some(root_path), Some(entry_path)) =
            (tab.uri.to_local_path(), entry.uri.to_local_path())
            && let Ok(rel) = entry_path.strip_prefix(&root_path)
            && rel.components().count() > 1
        {
            rel.to_string_lossy().into_owned()
        } else {
            entry.name.clone()
        };
        let mut text = format!(
            "{}  {}",
            display_name,
            format_size(entry.size, entry.is_dir_like()),
        );
        if entry.unix_mode.is_some() {
            text.push_str("  ");
            text.push_str(&format_unix_mode(entry.unix_mode));
        }
        text
    } else {
        tab.uri.scheme().to_string()
    };

    div()
        .h(px(STATUS_BAR_HEIGHT_PX))
        .flex_shrink_0()
        .w_full()
        .px_2p5()
        .bg(t.bg_panel)
        .border_t_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .overflow_hidden()
        .text_xs()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_color(t.text_secondary)
                        .flex_shrink_0()
                        .child(count_text),
                )
                .when(!is_graph, |el| {
                    el.child(
                        div()
                            .font_family(mono.clone())
                            .text_color(t.text_muted)
                            .flex_shrink_0()
                            .child(sort_spec_label(tab.model.sort)),
                    )
                })
                .child(
                    div()
                        .truncate()
                        .font_family(mono.clone())
                        .text_color(if view.status_message.is_some() {
                            t.accent
                        } else {
                            t.text_muted
                        })
                        .child(selection_text),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(t.text_muted)
                .font_family(mono)
                .child(if is_graph {
                    "Scroll Zoom  Drag Pan/Nodes  Double-click Open  Ctrl+1/2/3 Views"
                } else {
                    "Type to filter  Ctrl+P Fuzzy  Ctrl+Shift+P Cmds  Ctrl +/- Zoom  F4 Preview"
                }),
        )
        .into_any_element()
}
