//! GPUI Picker Mode UI state, validation helpers, and dialog header/footer bars
//! backing `org.freedesktop.impl.portal.FileChooser`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use scriba_core::{FileChooserFilter, FileChooserKind, FileChooserRequest, FileChooserResponse};

use crate::icons::{ICON_CHEVRON_DOWN_SVG, render_mono_svg};
use crate::theme::Theme;
use crate::views::workspace_view::WorkspaceView;

/// Runtime state for a `WorkspaceView` running in native FileChooser Picker Mode.
#[derive(Debug)]
pub struct FileChooserState {
    pub request: FileChooserRequest,
    pub filename_buf: String,
    pub editing_filename: bool,
    /// Index into `request.filters`, or `None` for "All Files".
    pub active_filter_ix: Option<usize>,
    pub filter_menu_open: bool,
    pub choice_values: HashMap<String, String>,
    pub confirm_overwrite: Option<PathBuf>,
    pub error_message: Option<String>,
    pub result_tx: Option<async_channel::Sender<FileChooserResponse>>,
}

impl FileChooserState {
    pub fn new(
        request: FileChooserRequest,
        result_tx: async_channel::Sender<FileChooserResponse>,
    ) -> Self {
        let filename_buf = if request.kind == FileChooserKind::SaveFile {
            request
                .current_name
                .clone()
                .or_else(|| {
                    request
                        .current_file
                        .as_deref()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .unwrap_or_default()
        } else {
            String::new()
        };

        let active_filter_ix = if let Some(ref cur) = request.current_filter {
            request
                .filters
                .iter()
                .position(|f| f.name == cur.name && f.rules == cur.rules)
                .or_else(|| (!request.filters.is_empty()).then_some(0))
        } else if !request.filters.is_empty() {
            Some(0)
        } else {
            None
        };

        let mut choice_values = HashMap::new();
        for ch in &request.choices {
            let initial = if !ch.initial.is_empty() {
                ch.initial.clone()
            } else if ch.options.is_empty() {
                "false".into()
            } else {
                ch.options[0].0.clone()
            };
            choice_values.insert(ch.id.clone(), initial);
        }

        let editing_filename = request.kind == FileChooserKind::SaveFile;
        Self {
            request,
            filename_buf,
            editing_filename,
            active_filter_ix,
            filter_menu_open: false,
            choice_values,
            confirm_overwrite: None,
            error_message: None,
            result_tx: Some(result_tx),
        }
    }

    pub fn active_filter(&self) -> Option<&FileChooserFilter> {
        self.active_filter_ix
            .and_then(|ix| self.request.filters.get(ix))
    }

    pub fn mode_badge(&self) -> &'static str {
        match (self.request.kind, self.request.directory) {
            (FileChooserKind::OpenFile, true) => "FOLDER",
            (FileChooserKind::OpenFile, false) if self.request.multiple => "OPEN MULTIPLE",
            (FileChooserKind::OpenFile, false) => "OPEN",
            (FileChooserKind::SaveFile, _) => "SAVE AS",
            (FileChooserKind::SaveFiles, _) => "SAVE FILES",
        }
    }

    pub fn accept_label(&self) -> String {
        if let Some(ref lbl) = self.request.accept_label
            && !lbl.trim().is_empty()
        {
            return lbl.clone();
        }
        match (self.request.kind, self.request.directory) {
            (FileChooserKind::OpenFile, true) => "Select Folder".into(),
            (FileChooserKind::OpenFile, false) => "Open".into(),
            (FileChooserKind::SaveFile, _) => "Save".into(),
            (FileChooserKind::SaveFiles, _) => "Save Here".into(),
        }
    }

    /// Validates and resolves the destination path for `SaveFile` inside `current_dir`.
    pub fn resolve_save_target(&self, current_dir: &Path) -> Result<PathBuf, String> {
        let name = self.filename_buf.trim();
        if name.is_empty() {
            return Err("Enter a filename".into());
        }
        if name == "." || name == ".." || name.contains('/') || name.contains('\0') {
            return Err("Filename cannot contain path separators".into());
        }
        Ok(current_dir.join(name))
    }

    /// Builds collision-safe target paths for `SaveFiles` inside `current_dir`.
    pub fn resolve_save_files_targets(&self, current_dir: &Path) -> Vec<PathBuf> {
        let mut used: Vec<PathBuf> = Vec::new();
        for raw in &self.request.save_files {
            let safe = raw
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                .unwrap_or("file");
            let mut candidate = current_dir.join(safe);
            if candidate.exists() || used.contains(&candidate) {
                let path = Path::new(safe);
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| safe.to_string());
                let ext = path
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_default();
                for n in 1..10_000 {
                    let alt = current_dir.join(format!("{stem} ({n}){ext}"));
                    if !alt.exists() && !used.contains(&alt) {
                        candidate = alt;
                        break;
                    }
                }
            }
            used.push(candidate);
        }
        used
    }

    pub fn build_response(&self, uris: Vec<String>) -> FileChooserResponse {
        let choices = self
            .request
            .choices
            .iter()
            .filter_map(|c| self.choice_values.get(&c.id).map(|v| (c.id.clone(), v.clone())))
            .collect();
        FileChooserResponse {
            cancelled: false,
            uris,
            choices,
            current_filter: self.active_filter().cloned(),
        }
    }

    /// Sends a response once if not already completed.
    pub fn finish(&mut self, resp: FileChooserResponse) {
        if let Some(tx) = self.result_tx.take() {
            let _ = tx.try_send(resp);
        }
    }
}

impl Drop for FileChooserState {
    fn drop(&mut self) {
        if let Some(tx) = self.result_tx.take() {
            let _ = tx.try_send(FileChooserResponse::cancelled());
        }
    }
}

/// Renders the bottom action bar (Mode badge, Filename, Filter, Choices, Overwrite banner, Accept).
pub fn render_file_chooser_footer(
    view: &WorkspaceView,
    _window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let fc = view.file_chooser.as_ref()?;
    let t = view.theme;

    let overwrite_banner = fc.confirm_overwrite.as_ref().map(|target| {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.to_string_lossy().into_owned());
        div()
            .w_full()
            .px_3()
            .py_2()
            .bg(t.bg_panel)
            .border_b_1()
            .border_color(t.warning)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_xs()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(t.warning)
                    .child(format!("\"{name}\" already exists. Replace it?")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("fc-overwrite-cancel")
                            .h(px(24.0))
                            .px_2p5()
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_color(t.text_secondary)
                            .hover(|s| s.bg(t.bg_hover))
                            .on_click(cx.listener(|this, _ev, _w, cx| {
                                if let Some(fc) = &mut this.file_chooser {
                                    fc.confirm_overwrite = None;
                                    cx.notify();
                                }
                            }))
                            .child("Keep Editing"),
                    )
                    .child(
                        div()
                            .id("fc-overwrite-confirm")
                            .h(px(24.0))
                            .px_2p5()
                            .rounded(px(5.0))
                            .bg(t.danger)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(gpui::rgb(0xffffff))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_file_chooser_overwrite(window, cx);
                            }))
                            .child("Replace"),
                    ),
            )
    });

    let filter_picker = (!fc.request.filters.is_empty()).then(|| {
        let active_label = fc
            .active_filter()
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "All Files".into());
        div()
            .relative()
            .flex_shrink_0()
            .child(
                div()
                    .id("fc-filter-btn")
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(6.0))
                    .bg(t.bg_input)
                    .border_1()
                    .border_color(if fc.filter_menu_open {
                        t.border_focused
                    } else {
                        t.border
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_primary)
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(|this, _ev, _w, cx| {
                        if let Some(fc) = &mut this.file_chooser {
                            fc.filter_menu_open = !fc.filter_menu_open;
                            cx.notify();
                        }
                    }))
                    .child(div().max_w(px(180.0)).truncate().child(active_label))
                    .child(render_mono_svg(
                        ICON_CHEVRON_DOWN_SVG,
                        11.0,
                        t.text_secondary,
                    )),
            )
            .when(fc.filter_menu_open, |el| {
                let mut items = div()
                    .absolute()
                    .bottom(px(34.0))
                    .right_0()
                    .min_w(px(180.0))
                    .p_1()
                    .rounded(px(8.0))
                    .bg(t.bg_panel)
                    .border_1()
                    .border_color(t.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_0p5();
                for (ix, f) in fc.request.filters.iter().enumerate() {
                    let selected = fc.active_filter_ix == Some(ix);
                    items = items.child(filter_menu_item(
                        SharedString::from(format!("fc-filter-opt-{ix}")),
                        f.name.clone(),
                        selected,
                        t,
                        cx.listener(move |this, _ev, _w, cx| {
                            this.set_file_chooser_filter(Some(ix), cx);
                        }),
                    ));
                }
                items = items.child(filter_menu_item(
                    "fc-filter-opt-all".into(),
                    "All Files".into(),
                    fc.active_filter_ix.is_none(),
                    t,
                    cx.listener(|this, _ev, _w, cx| {
                        this.set_file_chooser_filter(None, cx);
                    }),
                ));
                el.child(items)
            })
    });

    let mut choices_row = div().flex().items_center().gap_2().flex_wrap();
    for ch in &fc.request.choices {
        let cur_val = fc
            .choice_values
            .get(&ch.id)
            .cloned()
            .unwrap_or_default();
        let cid = ch.id.clone();
        if ch.options.is_empty() {
            let checked = cur_val == "true";
            choices_row = choices_row.child(
                div()
                    .id(SharedString::from(format!("fc-choice-{}", ch.id)))
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(if checked { t.accent } else { t.border })
                    .bg(if checked { t.bg_selected } else { t.bg_input })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_primary)
                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                        if let Some(fc) = &mut this.file_chooser {
                            let next = if fc.choice_values.get(&cid).map(String::as_str) == Some("true") {
                                "false"
                            } else {
                                "true"
                            };
                            fc.choice_values.insert(cid.clone(), next.into());
                            cx.notify();
                        }
                    }))
                    .child(if checked { "☑" } else { "☐" })
                    .child(ch.label.clone()),
            );
        } else {
            let display = ch
                .options
                .iter()
                .find(|(oid, _)| oid == &cur_val)
                .map(|(_, olbl)| olbl.clone())
                .unwrap_or_else(|| cur_val.clone());
            let opts = ch.options.clone();
            choices_row = choices_row.child(
                div()
                    .id(SharedString::from(format!("fc-choice-{}", ch.id)))
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.bg_input)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.text_primary)
                    .hover(|s| s.bg(t.bg_hover))
                    .on_click(cx.listener(move |this, _ev, _w, cx| {
                        if let Some(fc) = &mut this.file_chooser
                            && !opts.is_empty()
                        {
                            let cur = fc.choice_values.get(&cid).cloned().unwrap_or_default();
                            let ix = opts.iter().position(|(id, _)| id == &cur).unwrap_or(0);
                            let next = &opts[(ix + 1) % opts.len()].0;
                            fc.choice_values.insert(cid.clone(), next.clone());
                            cx.notify();
                        }
                    }))
                    .child(div().text_color(t.text_muted).child(format!("{}:", ch.label)))
                    .child(display),
            );
        }
    }

    let left_control: AnyElement = match fc.request.kind {
        FileChooserKind::SaveFile => div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child("Name"),
            )
            .child(
                div()
                    .id("fc-filename-input")
                    .flex_1()
                    .min_w_0()
                    .h(px(28.0))
                    .px_2p5()
                    .rounded(px(6.0))
                    .bg(t.bg_input)
                    .border_1()
                    .border_color(if fc.editing_filename {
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
                        if let Some(fc) = &mut this.file_chooser {
                            fc.editing_filename = true;
                            fc.filter_menu_open = false;
                            cx.notify();
                        }
                    }))
                    .child(if fc.filename_buf.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .child(div().text_color(t.text_muted).child("Enter filename…"))
                            .when(fc.editing_filename, |el| {
                                el.child(div().text_color(t.text_primary).child("▏"))
                            })
                    } else {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(t.text_primary)
                            .child(if fc.editing_filename {
                                format!("{}▏", fc.filename_buf)
                            } else {
                                fc.filename_buf.clone()
                            })
                    }),
            )
            .into_any_element(),
        FileChooserKind::SaveFiles => div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(t.text_secondary)
            .child(format!(
                "Saving {} file(s) into {}",
                fc.request.save_files.len(),
                view.active_pane_state().tab().uri.display_path()
            ))
            .into_any_element(),
        FileChooserKind::OpenFile => {
            let selected = view.active_selected_entries();
            let text = if fc.request.directory {
                let selected_dirs: Vec<_> =
                    selected.into_iter().filter(|e| e.is_dir_like()).collect();
                if selected_dirs.len() > 1 && fc.request.multiple {
                    format!("{} folders selected", selected_dirs.len())
                } else if let Some(dir) = selected_dirs.first() {
                    format!("Folder: {}", dir.uri.display_path())
                } else {
                    format!(
                        "Folder: {}",
                        view.active_pane_state().tab().uri.display_path()
                    )
                }
            } else {
                let selected_files: Vec<_> =
                    selected.into_iter().filter(|e| !e.is_dir_like()).collect();
                if selected_files.is_empty() {
                    if fc.request.multiple {
                        "Select files…".into()
                    } else {
                        "Select a file…".into()
                    }
                } else if selected_files.len() == 1 || !fc.request.multiple {
                    selected_files[0].name.clone()
                } else {
                    format!("{} files selected", selected_files.len())
                }
            };
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(t.text_secondary)
                .child(text)
                .into_any_element()
        }
    };

    let err_banner = fc.error_message.as_ref().map(|msg| {
        div()
            .px_3()
            .py_1()
            .bg(t.bg_panel)
            .border_b_1()
            .border_color(t.danger)
            .text_xs()
            .text_color(t.danger)
            .child(msg.clone())
    });

    let mode_badge = fc.mode_badge();
    let accept_label = fc.accept_label();
    Some(
        div()
            .w_full()
            .flex_shrink_0()
            .bg(t.bg_toolbar)
            .border_t_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .when_some(overwrite_banner, |el, b| el.child(b))
            .when_some(err_banner, |el, b| el.child(b))
            .child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2p5()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(t.bg_badge)
                            .border_1()
                            .border_color(t.border)
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.accent)
                            .child(mode_badge),
                    )
                    .child(left_control)
                    .when(!fc.request.choices.is_empty(), |el| el.child(choices_row))
                    .when_some(filter_picker, |el, fp| el.child(fp))
                    .child(
                        div()
                            .id("fc-btn-accept")
                            .h(px(28.0))
                            .px_4()
                            .flex_shrink_0()
                            .rounded(px(6.0))
                            .bg(t.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.on_accent)
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_file_chooser(window, cx);
                            }))
                            .child(accept_label),
                    ),
            )
            .into_any_element(),
    )
}

fn filter_menu_item(
    id: SharedString,
    label: String,
    selected: bool,
    t: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(26.0))
        .px_2p5()
        .rounded(px(5.0))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_xs()
        .when(selected, |el| {
            el.bg(t.bg_selected)
                .text_color(t.text_primary)
                .font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .when(!selected, |el| {
            el.text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
        })
        .on_click(on_click)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scriba_core::FileFilterRule;

    #[test]
    fn resolves_save_target_and_collision_safe_save_files() {
        let req = FileChooserRequest {
            kind: FileChooserKind::SaveFile,
            title: "Save".into(),
            accept_label: None,
            multiple: false,
            directory: false,
            current_folder: None,
            current_name: Some("doc.txt".into()),
            current_file: None,
            save_files: vec!["a.txt".into(), "a.txt".into()],
            filters: vec![FileChooserFilter {
                name: "Text".into(),
                rules: vec![FileFilterRule::Glob("*.txt".into())],
            }],
            current_filter: None,
            choices: Vec::new(),
        };
        let (tx, _rx) = async_channel::bounded(1);
        let mut fc = FileChooserState::new(req, tx);
        assert_eq!(fc.active_filter().map(|f| f.name.as_str()), Some("Text"));

        let tmp = std::env::temp_dir().join(format!("scriba-fc-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        assert_eq!(fc.resolve_save_target(&tmp).unwrap(), tmp.join("doc.txt"));

        fc.filename_buf = "bad/name.txt".into();
        assert!(fc.resolve_save_target(&tmp).is_err());

        let targets = fc.resolve_save_files_targets(&tmp);
        assert_eq!(targets.len(), 2);
        assert_ne!(targets[0], targets[1]);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mode_badge_covers_all_picker_modes() {
        let make = |kind, directory, multiple| {
            let req = FileChooserRequest {
                kind,
                title: "Pick".into(),
                accept_label: None,
                multiple,
                directory,
                current_folder: None,
                current_name: None,
                current_file: None,
                save_files: Vec::new(),
                filters: Vec::new(),
                current_filter: None,
                choices: Vec::new(),
            };
            let (tx, _rx) = async_channel::bounded(1);
            FileChooserState::new(req, tx)
        };

        assert_eq!(make(FileChooserKind::OpenFile, true, false).mode_badge(), "FOLDER");
        assert_eq!(make(FileChooserKind::OpenFile, true, true).mode_badge(), "FOLDER");
        assert_eq!(make(FileChooserKind::OpenFile, false, false).mode_badge(), "OPEN");
        assert_eq!(
            make(FileChooserKind::OpenFile, false, true).mode_badge(),
            "OPEN MULTIPLE"
        );
        assert_eq!(make(FileChooserKind::SaveFile, false, false).mode_badge(), "SAVE AS");
        assert_eq!(make(FileChooserKind::SaveFiles, false, false).mode_badge(), "SAVE FILES");
    }
}
