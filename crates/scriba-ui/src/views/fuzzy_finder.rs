use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, div, img,
    prelude::FluentBuilder, px,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use scriba_core::{ScribaUri, VfsEntry};

use crate::icons::{FALLBACK_FILE_SVG, render_folder_svg};
use crate::views::workspace_view::WorkspaceView;

/// Ranked match displayed inside the `Ctrl+P` fuzzy finder overlay.
#[derive(Clone, Debug)]
pub struct FuzzyMatch {
    pub uri: ScribaUri,
    pub name: String,
    pub is_dir: bool,
    pub score: u32,
}

/// State of the instant fuzzy finder overlay.
#[derive(Clone, Debug, Default)]
pub struct FuzzyFinderState {
    pub query: String,
    pub matches: Vec<FuzzyMatch>,
    pub selected: usize,
    pub search_gen: u64,
}

/// Ranks directory entries on a background thread using `nucleo-matcher`.
pub fn rank_entries(entries: &[VfsEntry], query: &str, limit: usize) -> Vec<FuzzyMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut sorted: Vec<&VfsEntry> = entries.iter().collect();
        sorted.sort_unstable_by(|a, b| {
            b.is_dir_like()
                .cmp(&a.is_dir_like())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        return sorted
            .into_iter()
            .take(limit)
            .map(|e| FuzzyMatch {
                uri: e.uri.clone(),
                name: e.name.clone(),
                is_dir: e.is_dir_like(),
                score: 0,
            })
            .collect();
    }

    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(trimmed, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored = Vec::new();

    for entry in entries {
        buf.clear();
        let hay = Utf32Str::new(&entry.name, &mut buf);
        if let Some(score) = pattern.score(hay, &mut matcher) {
            scored.push(FuzzyMatch {
                uri: entry.uri.clone(),
                name: entry.name.clone(),
                is_dir: e_is_dir(entry),
                score,
            });
        }
    }

    scored.sort_unstable_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    scored.truncate(limit);
    scored
}

fn e_is_dir(e: &VfsEntry) -> bool {
    e.is_dir_like()
}

const VISIBLE_FUZZY_ROWS: usize = 12;

pub fn render_fuzzy_finder(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let state = view.fuzzy_finder.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let total = state.matches.len();
    let selected_clamped = state.selected.min(total.saturating_sub(1));
    let win_start = selected_clamped.saturating_sub(VISIBLE_FUZZY_ROWS - 1);
    let win_end = (win_start + VISIBLE_FUZZY_ROWS).min(total);

    let mut rows = div().flex().flex_col().gap_0p5().max_h(px(320.0)).overflow_hidden();
    if state.matches.is_empty() {
        rows = rows.child(
            div()
                .px_3()
                .py_3()
                .text_xs()
                .text_color(t.text_muted)
                .child("No matching files"),
        );
    } else {
        for (ix, m) in state.matches[win_start..win_end].iter().enumerate() {
            let abs_ix = win_start + ix;
            let selected = abs_ix == selected_clamped;
            let uri = m.uri.clone();
            let is_dir = m.is_dir;
            let icon_el: AnyElement = if is_dir {
                render_folder_svg(15.0, false, t.accent_dir)
            } else if let Some(path) = view.services.interop.resolve_file_icon_path(&m.name, None) {
                img(path)
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                gpui::svg()
                    .data(FALLBACK_FILE_SVG)
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_shrink_0()
                    .text_color(t.text_muted)
                    .into_any_element()
            };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("fuzzy-{abs_ix}")))
                    .h(px(26.0))
                    .px_2p5()
                    .rounded(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .text_xs()
                    .when(selected, |el| el.bg(t.bg_selected).text_color(t.text_primary))
                    .when(!selected, |el| {
                        el.text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.accept_fuzzy_match(uri.clone(), is_dir, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(icon_el)
                            .child(div().truncate().child(m.name.clone())),
                    ),
            );
        }
    }

    Some(
        div()
            .id("fuzzy-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000077))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _w, cx| {
                    this.fuzzy_finder = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("fuzzy-card")
                    .w(px(520.0))
                    .p_2()
                    .rounded(px(6.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border_focused)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .h(px(28.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(t.bg_input)
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .font_family(mono)
                            .child(
                                div()
                                    .text_color(t.text_primary)
                                    .child(format!("{}▏", state.query)),
                            )
                            .child(
                                div()
                                    .text_color(t.text_muted)
                                    .child(format!("{} matches", state.matches.len())),
                            ),
                    )
                    .child(rows),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use scriba_core::FileKind;

    use super::*;

    fn entry(name: &str, kind: FileKind) -> VfsEntry {
        VfsEntry {
            uri: ScribaUri::from_local_path(Path::new("/tmp")).join(name),
            name: name.into(),
            display_name: None,
            kind,
            size: 0,
            modified: None,
            accessed: None,
            created: None,
            mime_type: None,
            icon_name: None,
            is_hidden: false,
            is_readable: true,
            is_writable: true,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        }
    }

    #[test]
    fn ranks_fuzzy_matches_and_handles_empty_query() {
        let entries = vec![
            entry("workspace_view.rs", FileKind::File),
            entry("notes.md", FileKind::File),
            entry("src", FileKind::Directory),
            entry("Cargo.toml", FileKind::File),
        ];

        let all = rank_entries(&entries, "", 10);
        let all_names: Vec<&str> = all.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            all_names,
            vec!["src", "Cargo.toml", "notes.md", "workspace_view.rs"]
        );

        let matched = rank_entries(&entries, "wkv", 10);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].name, "workspace_view.rs");

        let ci = rank_entries(&entries, "cargo", 10);
        assert_eq!(ci.len(), 1);
        assert_eq!(ci[0].name, "Cargo.toml");
    }
}
