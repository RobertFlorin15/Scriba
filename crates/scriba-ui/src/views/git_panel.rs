use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, div,
    prelude::FluentBuilder, px, rgb, uniform_list,
};
use scriba_core::{GitCommitSummary, GitDiffLineKind, GitDiffView, GitFileChange, GitFileState};

use crate::icons::{
    ICON_CLOSE_SM_SVG, ICON_GIT_BRANCH_SVG, ICON_GIT_PULL_SVG, ICON_GIT_PUSH_SVG,
    ICON_REFRESH_SVG, render_mono_svg,
};
use crate::theme::{GIT_PANEL_WIDTH_PX, Theme};
use crate::views::workspace_view::WorkspaceView;

/// Active tab inside the docked Git Inspector panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GitPanelTab {
    #[default]
    Changes,
    History,
}

/// UI state for the right-docked Git Inspector panel.
#[derive(Clone, Debug)]
pub struct GitPanelState {
    pub active_tab: GitPanelTab,
    pub history: Vec<GitCommitSummary>,
    pub history_scroll: UniformListScrollHandle,
    pub history_loading: bool,
    pub selected_change: Option<(String, bool)>,
    pub selected_commit: Option<String>,
    pub diff: Option<GitDiffView>,
    pub diff_loading: bool,
    pub commit_message: String,
    pub editing_commit: bool,
    pub busy_action: Option<&'static str>,
}

impl Default for GitPanelState {
    fn default() -> Self {
        Self {
            active_tab: GitPanelTab::Changes,
            history: Vec::new(),
            history_scroll: UniformListScrollHandle::new(),
            history_loading: false,
            selected_change: None,
            selected_commit: None,
            diff: None,
            diff_loading: false,
            commit_message: String::new(),
            editing_commit: false,
            busy_action: None,
        }
    }
}

/// Consistent theme color mapping for Git status badges and file tints.
pub fn git_status_color(state: GitFileState, t: Theme) -> Hsla {
    match state {
        GitFileState::Modified | GitFileState::Renamed => t.warning,
        GitFileState::Added | GitFileState::Untracked => t.accent_exec,
        GitFileState::Deleted | GitFileState::Conflicted => t.danger,
        GitFileState::Ignored => t.text_muted,
    }
}

fn avatar_color_for(name: &str) -> Hsla {
    const PALETTE: [u32; 8] = [
        0x3b82f6, 0x10b981, 0xf59e0b, 0xef4444, 0x8b5cf6, 0x06b6d4, 0xec4899, 0x84cc16,
    ];
    let mut hash: usize = 0;
    for b in name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(b as usize);
    }
    rgb(PALETTE[hash % PALETTE.len()]).into()
}

fn avatar_initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into())
}

/// Renders the docked right-hand Git Inspector (`Changes` + `History` + Diff viewer).
pub fn render_git_panel(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    if !view.git_panel_visible {
        return None;
    }
    let snap = view.git_snapshot.as_ref()?;
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let panel = &view.git_panel;
    let dirty_count = snap.total_dirty();
    let staged_count = snap.staged_count();
    let ab_label = match (snap.ahead, snap.behind) {
        (0, 0) => String::new(),
        (a, 0) => format!(" ↑{a}"),
        (0, b) => format!(" ↓{b}"),
        (a, b) => format!(" ↑{a} ↓{b}"),
    };

    let header = div()
        .h(px(36.0))
        .flex_shrink_0()
        .w_full()
        .px_2p5()
        .bg(t.bg_toolbar)
        .border_b_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1p5()
                .child(render_mono_svg(ICON_GIT_BRANCH_SVG, 13.0, t.accent))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(format!("{}{}", snap.branch, ab_label)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .flex_shrink_0()
                .child(git_icon_btn(
                    "git-btn-pull",
                    ICON_GIT_PULL_SVG,
                    panel.busy_action.is_none(),
                    t,
                    cx.listener(|this, _ev, _w, cx| this.git_pull(cx)),
                ))
                .child(git_icon_btn(
                    "git-btn-push",
                    ICON_GIT_PUSH_SVG,
                    panel.busy_action.is_none(),
                    t,
                    cx.listener(|this, _ev, _w, cx| this.git_push(cx)),
                ))
                .child(git_icon_btn(
                    "git-btn-refresh",
                    ICON_REFRESH_SVG,
                    true,
                    t,
                    cx.listener(|this, _ev, _w, cx| {
                        this.refresh_git_state(cx);
                        if this.git_panel.active_tab == GitPanelTab::History {
                            this.git_load_history(cx);
                        }
                    }),
                ))
                .child(git_icon_btn(
                    "git-btn-close",
                    ICON_CLOSE_SM_SVG,
                    true,
                    t,
                    cx.listener(|this, _ev, _w, cx| {
                        this.git_panel_visible = false;
                        this.git_panel.editing_commit = false;
                        cx.notify();
                    }),
                )),
        );

    let tab_bar = div()
        .h(px(32.0))
        .flex_shrink_0()
        .w_full()
        .bg(t.bg_panel)
        .border_b_1()
        .border_color(t.border)
        .grid()
        .grid_cols(2)
        .child(git_tab_btn(
            "git-tab-changes",
            if dirty_count > 0 {
                format!("Changes ({dirty_count})")
            } else {
                "Changes".into()
            },
            panel.active_tab == GitPanelTab::Changes,
            t,
            cx.listener(|this, _ev, _w, cx| {
                this.git_panel.active_tab = GitPanelTab::Changes;
                this.git_panel.selected_commit = None;
                this.git_panel.diff = None;
                cx.notify();
            }),
        ))
        .child(git_tab_btn(
            "git-tab-history",
            "History".into(),
            panel.active_tab == GitPanelTab::History,
            t,
            cx.listener(|this, _ev, _w, cx| {
                this.git_panel.active_tab = GitPanelTab::History;
                this.git_panel.editing_commit = false;
                this.git_panel.selected_change = None;
                this.git_panel.diff = None;
                this.git_load_history(cx);
                cx.notify();
            }),
        ));

    let body: AnyElement = match panel.active_tab {
        GitPanelTab::Changes => render_changes_tab(view, &snap.changes, staged_count, mono, t, cx),
        GitPanelTab::History => render_history_tab(view, mono, t, cx),
    };

    Some(
        div()
            .id("scriba-git-panel")
            .w(px(GIT_PANEL_WIDTH_PX))
            .flex_shrink_0()
            .h_full()
            .bg(t.bg_panel)
            .border_l_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                cx.stop_propagation();
            })
            .child(header)
            .child(tab_bar)
            .child(body)
            .into_any_element(),
    )
}

fn render_changes_tab(
    view: &WorkspaceView,
    changes: &[GitFileChange],
    staged_count: usize,
    mono: SharedString,
    t: Theme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let panel = &view.git_panel;
    let staged: Vec<&GitFileChange> = changes.iter().filter(|c| c.staged.is_some()).collect();
    let unstaged: Vec<&GitFileChange> = changes.iter().filter(|c| c.unstaged.is_some()).collect();

    let mut list_content = div().flex().flex_col().gap_1().py_1p5();
    if changes.is_empty() {
        list_content = list_content.child(
            div()
                .px_3()
                .py_6()
                .flex()
                .justify_center()
                .text_xs()
                .text_color(t.text_muted)
                .child("Working tree clean"),
        );
    } else {
        if !staged.is_empty() {
            list_content = list_content.child(section_header(
                "git-unstage-all",
                format!("STAGED ({})", staged.len()),
                "Unstage All",
                t,
                cx.listener(|this, _ev, _w, cx| this.git_unstage_all(cx)),
            ));
            for (ix, ch) in staged.into_iter().enumerate() {
                let Some(st) = ch.staged else { continue };
                let is_sel = panel
                    .selected_change
                    .as_ref()
                    .is_some_and(|(p, s)| *s && p == &ch.repo_rel_path);
                let rel_click = ch.repo_rel_path.clone();
                let rel_btn = ch.repo_rel_path.clone();
                list_content = list_content.child(change_row(
                    SharedString::from(format!("git-staged-{ix}")),
                    SharedString::from(format!("git-unstage-{ix}")),
                    &ch.repo_rel_path,
                    st,
                    "−",
                    is_sel,
                    mono.clone(),
                    t,
                    cx.listener(move |this, _ev, _w, cx| {
                        this.git_load_working_diff(rel_click.clone(), true, false, cx);
                    }),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.git_unstage(rel_btn.clone(), cx);
                    }),
                ));
            }
        }

        if !unstaged.is_empty() {
            list_content = list_content.child(section_header(
                "git-stage-all",
                format!("CHANGES ({})", unstaged.len()),
                "Stage All",
                t,
                cx.listener(|this, _ev, _w, cx| this.git_stage_all(cx)),
            ));
            for (ix, ch) in unstaged.into_iter().enumerate() {
                let Some(st) = ch.unstaged else { continue };
                let untracked = st == GitFileState::Untracked;
                let is_sel = panel
                    .selected_change
                    .as_ref()
                    .is_some_and(|(p, s)| !*s && p == &ch.repo_rel_path);
                let rel_click = ch.repo_rel_path.clone();
                let rel_btn = ch.repo_rel_path.clone();
                list_content = list_content.child(change_row(
                    SharedString::from(format!("git-unstaged-{ix}")),
                    SharedString::from(format!("git-stage-{ix}")),
                    &ch.repo_rel_path,
                    st,
                    "+",
                    is_sel,
                    mono.clone(),
                    t,
                    cx.listener(move |this, _ev, _w, cx| {
                        this.git_load_working_diff(rel_click.clone(), false, untracked, cx);
                    }),
                    cx.listener(move |this, _ev, _w, cx| {
                        this.git_stage(rel_btn.clone(), cx);
                    }),
                ));
            }
        }
    }

    let can_commit =
        !panel.commit_message.trim().is_empty() && staged_count > 0 && panel.busy_action.is_none();
    let commit_bar = div()
        .flex_shrink_0()
        .w_full()
        .p_2p5()
        .bg(t.bg_toolbar)
        .border_t_1()
        .border_color(t.border)
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .id("git-commit-input")
                .h(px(32.0))
                .px_2p5()
                .rounded(px(6.0))
                .bg(t.bg_input)
                .border_1()
                .border_color(if panel.editing_commit {
                    t.border_focused
                } else {
                    t.border
                })
                .flex()
                .items_center()
                .cursor_text()
                .text_xs()
                .overflow_hidden()
                .on_click(cx.listener(|this, _ev, _w, cx| {
                    this.input_mode = crate::state::InputMode::None;
                    this.git_panel.editing_commit = true;
                    cx.notify();
                }))
                .child(if panel.commit_message.is_empty() {
                    if panel.editing_commit {
                        div()
                            .flex()
                            .items_center()
                            .child(div().text_color(t.text_muted).child("Commit message…"))
                            .child(div().text_color(t.text_primary).child("▏"))
                    } else {
                        div().text_color(t.text_muted).child("Commit message…")
                    }
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text_primary)
                        .child(if panel.editing_commit {
                            format!("{}▏", panel.commit_message)
                        } else {
                            panel.commit_message.clone()
                        })
                }),
        )
        .child(
            div()
                .id("git-commit-btn")
                .h(px(28.0))
                .w_full()
                .rounded(px(6.0))
                .bg(t.accent)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
                .when(can_commit, |el| {
                    el.cursor_pointer()
                        .on_click(cx.listener(|this, _ev, _w, cx| this.git_commit(cx)))
                })
                .when(!can_commit, |el| el.opacity(0.42))
                .child(if staged_count > 0 {
                    format!("Commit ({staged_count} staged)")
                } else {
                    "Commit".into()
                }),
        );

    let diff_section = render_diff_section(panel, 210.0, mono, t, cx);

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .id("git-changes-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .child(list_content),
        )
        .when_some(diff_section, |el, diff| el.child(diff))
        .child(commit_bar)
        .into_any_element()
}

fn render_history_tab(
    view: &WorkspaceView,
    mono: SharedString,
    t: Theme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let panel = &view.git_panel;
    let count = panel.history.len();

    let list_el: AnyElement = if panel.history_loading && count == 0 {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(t.text_muted)
            .child("Loading history…")
            .into_any_element()
    } else if count == 0 {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(t.text_muted)
            .child("No commits yet")
            .into_any_element()
    } else {
        let scroll = panel.history_scroll.clone();
        let mono_list = mono.clone();
        uniform_list(
            "git-history-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let t = this.theme;
                let mut rows = Vec::with_capacity(range.len());
                for ix in range {
                    let Some(commit) = this.git_panel.history.get(ix) else {
                        continue;
                    };
                    let is_sel = this
                        .git_panel
                        .selected_commit
                        .as_deref()
                        .is_some_and(|s| s == commit.full_sha);
                    let sha = commit.full_sha.clone();
                    let av_bg = avatar_color_for(&commit.author_name);
                    let initial = avatar_initial(&commit.author_name);
                    rows.push(
                        div()
                            .id(SharedString::from(format!("git-commit-{ix}")))
                            .h(px(52.0))
                            .w_full()
                            .px_3()
                            .py_1p5()
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_1()
                            .cursor_pointer()
                            .when(is_sel, |el| el.bg(t.bg_selected))
                            .when(!is_sel, |el| el.hover(|s| s.bg(t.bg_hover)))
                            .on_click(cx.listener(move |this, _ev, _w, cx| {
                                this.git_load_commit_diff(sha.clone(), cx);
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child(commit.subject.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .child(
                                        div()
                                            .w(px(15.0))
                                            .h(px(15.0))
                                            .flex_shrink_0()
                                            .rounded(px(999.0))
                                            .bg(av_bg)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(9.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child(initial),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!(
                                                "{} · {}",
                                                commit.author_name, commit.relative_time
                                            )),
                                    )
                                    .child(div().text_color(t.text_muted).child("·"))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(mono_list.clone())
                                            .text_color(t.text_muted)
                                            .child(commit.short_sha.clone()),
                                    ),
                            ),
                    );
                }
                rows
            }),
        )
        .track_scroll(&scroll)
        .size_full()
        .into_any_element()
    };

    let diff_section = render_diff_section(panel, 230.0, mono, t, cx);

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(list_el))
        .when_some(diff_section, |el, diff| el.child(diff))
        .into_any_element()
}

fn render_diff_section(
    panel: &GitPanelState,
    height_px: f32,
    mono: SharedString,
    t: Theme,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    if !panel.diff_loading && panel.diff.is_none() {
        return None;
    }

    let title = panel
        .diff
        .as_ref()
        .map(|d| d.title.clone())
        .unwrap_or_else(|| "Loading diff…".into());

    let added_bg = {
        let mut c = t.accent_exec;
        c.a = if t.is_dark { 0.14 } else { 0.16 };
        c
    };
    let removed_bg = {
        let mut c = t.danger;
        c.a = if t.is_dark { 0.14 } else { 0.16 };
        c
    };

    let lines_el: AnyElement = if panel.diff_loading {
        div()
            .p_3()
            .text_xs()
            .text_color(t.text_muted)
            .child("Loading diff…")
            .into_any_element()
    } else if let Some(diff) = &panel.diff {
        if diff.lines.is_empty() {
            div()
                .p_3()
                .text_xs()
                .text_color(t.text_muted)
                .child("No textual diff")
                .into_any_element()
        } else {
            let mut col = div().flex().flex_col().py_1().font_family(mono).text_size(px(10.5));
            for line in &diff.lines {
                let (bg, fg) = match line.kind {
                    GitDiffLineKind::Added => (Some(added_bg), t.accent_exec),
                    GitDiffLineKind::Removed => (Some(removed_bg), t.danger),
                    GitDiffLineKind::HunkHeader => (None, t.accent),
                    GitDiffLineKind::FileHeader => (None, t.text_muted),
                    GitDiffLineKind::Context => (None, t.text_secondary),
                };
                col = col.child(
                    div()
                        .w_full()
                        .px_2()
                        .when_some(bg, |el, c| el.bg(c))
                        .text_color(fg)
                        .truncate()
                        .child(line.text.clone()),
                );
            }
            if diff.truncated {
                col = col.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_color(t.text_muted)
                        .child("… diff truncated (first 300 lines)"),
                );
            }
            col.into_any_element()
        }
    } else {
        return None;
    };

    Some(
        div()
            .h(px(height_px))
            .flex_shrink_0()
            .w_full()
            .bg(t.bg_canvas)
            .border_t_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(26.0))
                    .flex_shrink_0()
                    .px_2()
                    .bg(t.bg_toolbar)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(t.text_secondary)
                            .child(title),
                    )
                    .child(git_icon_btn(
                        "git-diff-close",
                        ICON_CLOSE_SM_SVG,
                        true,
                        t,
                        cx.listener(|this, _ev, _w, cx| {
                            this.git_panel.diff = None;
                            this.git_panel.selected_change = None;
                            this.git_panel.selected_commit = None;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .id("git-diff-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(lines_el),
            )
            .into_any_element(),
    )
}

fn section_header(
    btn_id: &'static str,
    label: String,
    action_label: &'static str,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .px_2p5()
        .pt_1p5()
        .pb_0p5()
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(label)
        .child(
            div()
                .id(btn_id)
                .px_1p5()
                .py_0p5()
                .rounded(px(4.0))
                .cursor_pointer()
                .text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                .on_click(on_click)
                .child(action_label),
        )
}

#[allow(clippy::too_many_arguments)]
fn change_row(
    row_id: SharedString,
    btn_id: SharedString,
    path: &str,
    state: GitFileState,
    action_glyph: &'static str,
    selected: bool,
    mono: SharedString,
    t: Theme,
    on_select: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_action: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let color = git_status_color(state, t);
    let file_label = path.to_string();
    div()
        .id(row_id)
        .h(px(26.0))
        .mx_1p5()
        .px_2()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .cursor_pointer()
        .text_xs()
        .when(selected, |el| el.bg(t.bg_selected))
        .when(!selected, |el| el.hover(|s| s.bg(t.bg_hover)))
        .on_click(on_select)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .font_family(mono)
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_size(px(10.5))
                        .text_color(color)
                        .child(state.badge()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text_primary)
                        .child(file_label),
                ),
        )
        .child(
            div()
                .id(btn_id)
                .w(px(20.0))
                .h(px(20.0))
                .flex_shrink_0()
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_badge).text_color(t.text_primary))
                .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                    cx.stop_propagation();
                })
                .on_click(on_action)
                .child(action_glyph),
        )
}

fn git_tab_btn(
    id: &'static str,
    label: String,
    active: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_xs()
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .border_b_2()
        .border_color(if active { t.accent } else { t.border })
        .text_color(if active {
            t.text_primary
        } else {
            t.text_secondary
        })
        .when(!active, |el| el.hover(|s| s.bg(t.bg_hover)))
        .on_click(on_click)
        .child(label)
}

fn git_icon_btn(
    id: &'static str,
    icon_svg: &'static [u8],
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(22.0))
        .h(px(22.0))
        .flex_shrink_0()
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(t.bg_hover))
                .on_click(on_click)
        })
        .when(!enabled, |el| el.opacity(0.4))
        .child(render_mono_svg(icon_svg, 12.0, t.text_secondary))
}
