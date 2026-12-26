use gpui::{Task, UniformListScrollHandle};
use scriba_core::ScribaUri;

use crate::state::DirModel;
use crate::views::graph_view::GraphState;

/// Identifier for either side of the Dual-Pane split view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaneId {
    Left,
    Right,
}

impl PaneId {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    pub fn element_key(self) -> &'static str {
        match self {
            Self::Left => "pane-left",
            Self::Right => "pane-right",
        }
    }
}

/// Directory presentation mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    List,
    #[default]
    Grid,
    Graph,
}

/// Dimensions derived from the current Grid View zoom level (`0..=5`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridZoomMetrics {
    pub percent: u16,
    pub tile_min_w: f32,
    pub row_h: f32,
    pub box_w: f32,
    pub box_h: f32,
    pub icon_px: f32,
}

pub const GRID_ZOOM_LEVELS: &[GridZoomMetrics] = &[
    GridZoomMetrics {
        percent: 70,
        tile_min_w: 104.0,
        row_h: 116.0,
        box_w: 56.0,
        box_h: 46.0,
        icon_px: 44.0,
    },
    GridZoomMetrics {
        percent: 85,
        tile_min_w: 124.0,
        row_h: 132.0,
        box_w: 68.0,
        box_h: 54.0,
        icon_px: 54.0,
    },
    GridZoomMetrics {
        percent: 100,
        tile_min_w: 146.0,
        row_h: 148.0,
        box_w: 80.0,
        box_h: 64.0,
        icon_px: 64.0,
    },
    GridZoomMetrics {
        percent: 125,
        tile_min_w: 174.0,
        row_h: 174.0,
        box_w: 100.0,
        box_h: 82.0,
        icon_px: 80.0,
    },
    GridZoomMetrics {
        percent: 150,
        tile_min_w: 204.0,
        row_h: 202.0,
        box_w: 122.0,
        box_h: 100.0,
        icon_px: 96.0,
    },
    GridZoomMetrics {
        percent: 185,
        tile_min_w: 242.0,
        row_h: 234.0,
        box_w: 148.0,
        box_h: 120.0,
        icon_px: 116.0,
    },
];

pub const DEFAULT_GRID_ZOOM_LEVEL: usize = 2;

const COMPOUND_RENAME_EXTS: &[&str] = &[
    ".tar.gz",
    ".tar.xz",
    ".tar.bz2",
    ".tar.zst",
    ".tar.lzma",
];

/// Returns the byte offset where the editable filename stem ends before its extension,
/// matching Nautilus's smart rename selection behavior.
pub fn rename_stem_end(name: &str, is_dir: bool) -> usize {
    if is_dir || name.is_empty() {
        return name.len();
    }
    let lower = name.to_ascii_lowercase();
    for ext in COMPOUND_RENAME_EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return name.len() - ext.len();
        }
    }
    if let Some(dot) = name.rfind('.')
        && dot > 0
        && dot + 1 < name.len()
    {
        return dot;
    }
    name.len()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// UTF-8-safe single-line text editor state supporting cursor movement and selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditState {
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
}

impl TextEditState {
    pub fn empty() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: 0,
        }
    }

    pub fn new(text: String) -> Self {
        let len = text.len();
        Self {
            text,
            cursor: len,
            anchor: len,
        }
    }

    pub fn new_selected_all(text: String) -> Self {
        let len = text.len();
        Self {
            text,
            cursor: len,
            anchor: 0,
        }
    }

    pub fn for_rename(name: String, is_dir: bool) -> Self {
        let stem_end = rename_stem_end(&name, is_dir);
        Self {
            text: name,
            cursor: stem_end,
            anchor: 0,
        }
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        if self.cursor == self.anchor {
            None
        } else {
            Some((self.cursor.min(self.anchor), self.cursor.max(self.anchor)))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (lo, hi) = self.selection_range()?;
        self.text.get(lo..hi)
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((lo, hi)) = self.selection_range() else {
            return false;
        };
        self.text.replace_range(lo..hi, "");
        self.cursor = lo;
        self.anchor = lo;
        true
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let (lo, hi) = self.selection_range()?;
        let removed = self.text[lo..hi].to_string();
        self.text.replace_range(lo..hi, "");
        self.cursor = lo;
        self.anchor = lo;
        Some(removed)
    }

    fn prev_char_boundary(&self, pos: usize) -> usize {
        self.text[..pos.min(self.text.len())]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        let pos = pos.min(self.text.len());
        self.text[pos..]
            .chars()
            .next()
            .map(|c| pos + c.len_utf8())
            .unwrap_or(self.text.len())
    }

    fn prev_word_boundary(&self, pos: usize) -> usize {
        let slice = &self.text[..pos.min(self.text.len())];
        let mut iter = slice.char_indices().rev().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if is_word_char(ch) {
                break;
            }
            iter.next();
        }
        let mut boundary = 0;
        for (idx, ch) in iter {
            if !is_word_char(ch) {
                break;
            }
            boundary = idx;
        }
        boundary
    }

    fn next_word_boundary(&self, pos: usize) -> usize {
        let pos = pos.min(self.text.len());
        let slice = &self.text[pos..];
        let mut iter = slice.char_indices().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if is_word_char(ch) {
                break;
            }
            iter.next();
        }
        while let Some(&(rel, ch)) = iter.peek() {
            if !is_word_char(ch) {
                return pos + rel;
            }
            iter.next();
        }
        self.text.len()
    }

    pub fn move_left(&mut self, extend: bool, word: bool) {
        if !extend && let Some((lo, _)) = self.selection_range() {
            self.cursor = lo;
            self.anchor = lo;
            return;
        }
        self.cursor = if word {
            self.prev_word_boundary(self.cursor)
        } else {
            self.prev_char_boundary(self.cursor)
        };
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn move_right(&mut self, extend: bool, word: bool) {
        if !extend && let Some((_, hi)) = self.selection_range() {
            self.cursor = hi;
            self.anchor = hi;
            return;
        }
        self.cursor = if word {
            self.next_word_boundary(self.cursor)
        } else {
            self.next_char_boundary(self.cursor)
        };
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn move_home(&mut self, extend: bool) {
        self.cursor = 0;
        if !extend {
            self.anchor = 0;
        }
    }

    pub fn move_end(&mut self, extend: bool) {
        self.cursor = self.text.len();
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        let pos = self.cursor.min(self.text.len());
        self.text.insert_str(pos, s);
        self.cursor = pos + s.len();
        self.anchor = self.cursor;
    }

    pub fn backspace(&mut self, word: bool) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let start = if word {
            self.prev_word_boundary(self.cursor)
        } else {
            self.prev_char_boundary(self.cursor)
        };
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        self.anchor = start;
    }

    pub fn delete_forward(&mut self, word: bool) {
        if self.delete_selection() {
            return;
        }
        if self.cursor >= self.text.len() {
            return;
        }
        let end = if word {
            self.next_word_boundary(self.cursor)
        } else {
            self.next_char_boundary(self.cursor)
        };
        self.text.replace_range(self.cursor..end, "");
        self.anchor = self.cursor;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = 0;
    }
}

/// Active inline editing / modal input mode (suppresses Vim single-key bindings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputMode {
    None,
    PathEdit(TextEditState),
    Filter { buffer: String },
    NewFolder(TextEditState),
    NewFile(TextEditState),
    Rename { target: ScribaUri, edit: TextEditState },
}

impl InputMode {
    pub fn path_edit(path: String) -> Self {
        Self::PathEdit(TextEditState::new(path))
    }

    pub fn new_folder() -> Self {
        Self::NewFolder(TextEditState::empty())
    }

    pub fn new_file() -> Self {
        Self::NewFile(TextEditState::empty())
    }

    pub fn rename(target: ScribaUri, name: String, is_dir: bool) -> Self {
        Self::Rename {
            target,
            edit: TextEditState::for_rename(name, is_dir),
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn text_edit_mut(&mut self) -> Option<&mut TextEditState> {
        match self {
            Self::PathEdit(edit) | Self::NewFolder(edit) | Self::NewFile(edit) => Some(edit),
            Self::Rename { edit, .. } => Some(edit),
            Self::None | Self::Filter { .. } => None,
        }
    }

    pub fn buffer_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::None => None,
            Self::Filter { buffer } => Some(buffer),
            Self::PathEdit(edit) | Self::NewFolder(edit) | Self::NewFile(edit) => {
                Some(&mut edit.text)
            }
            Self::Rename { edit, .. } => Some(&mut edit.text),
        }
    }
}

/// State of a single directory tab inside a pane.
pub struct TabState {
    pub uri: ScribaUri,
    pub back_stack: Vec<ScribaUri>,
    pub forward_stack: Vec<ScribaUri>,
    pub model: DirModel,
    pub view_mode: ViewMode,
    pub scroll_handle: UniformListScrollHandle,
    pub graph: GraphState,
}

impl TabState {
    pub fn new(uri: ScribaUri) -> Self {
        Self {
            uri,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            model: DirModel::default(),
            view_mode: ViewMode::Grid,
            scroll_handle: UniformListScrollHandle::new(),
            graph: GraphState::default(),
        }
    }

    /// Short display title for the tab strip.
    pub fn title(&self) -> String {
        if self.uri.scheme() == "trash" {
            return "Trash".into();
        }
        self.uri
            .file_name()
            .unwrap_or_else(|| self.uri.display_path())
    }
}

/// State of a file browser pane (multi-tab container + async task handles).
pub struct PaneState {
    pub id: PaneId,
    pub tabs: Vec<TabState>,
    pub active_tab: usize,
    pub load_gen: u64,
    pub sort_gen: u64,
    pub search_gen: u64,
    pub graph_gen: u64,
    pub load_task: Option<Task<()>>,
    pub watch_task: Option<Task<()>>,
    pub sort_task: Option<Task<()>>,
    pub search_task: Option<Task<()>>,
    pub graph_task: Option<Task<()>>,
    /// Newly created item URI to select and scroll into view on the next refresh.
    pub pending_highlight_uri: Option<ScribaUri>,
}

impl PaneState {
    pub fn new(id: PaneId, initial_uri: ScribaUri) -> Self {
        Self {
            id,
            tabs: vec![TabState::new(initial_uri)],
            active_tab: 0,
            load_gen: 0,
            sort_gen: 0,
            search_gen: 0,
            graph_gen: 0,
            load_task: None,
            watch_task: None,
            sort_task: None,
            search_task: None,
            graph_task: None,
            pending_highlight_uri: None,
        }
    }

    pub fn tab(&self) -> &TabState {
        &self.tabs[self.active_tab]
    }

    pub fn tab_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.active_tab]
    }

    pub fn next_load_gen(&mut self) -> u64 {
        self.load_gen = self.load_gen.wrapping_add(1);
        self.load_gen
    }

    pub fn next_sort_gen(&mut self) -> u64 {
        self.sort_gen = self.sort_gen.wrapping_add(1);
        self.sort_gen
    }

    pub fn next_search_gen(&mut self) -> u64 {
        self.search_gen = self.search_gen.wrapping_add(1);
        self.search_gen
    }

    pub fn next_graph_gen(&mut self) -> u64 {
        self.graph_gen = self.graph_gen.wrapping_add(1);
        self.graph_gen
    }
}

#[cfg(test)]
mod tests {
    use super::{TextEditState, rename_stem_end};

    #[test]
    fn rename_stem_selection_matches_nautilus() {
        let cases = [
            ("report.pdf", false, "report"),
            ("backup.tar.gz", false, "backup"),
            ("archive.TAR.XZ", false, "archive"),
            ("my.photo.v2.png", false, "my.photo.v2"),
            (".gitignore", false, ".gitignore"),
            (".env.local", false, ".env"),
            ("Makefile", false, "Makefile"),
            ("weird.", false, "weird."),
            ("raport_finală.docx", false, "raport_finală"),
            ("v1.2.3", true, "v1.2.3"),
        ];
        for (name, is_dir, expected_stem) in cases {
            let end = rename_stem_end(name, is_dir);
            assert_eq!(&name[..end], expected_stem, "for {name} (is_dir={is_dir})");
        }
    }

    #[test]
    fn text_edit_navigation_selection_and_editing() {
        // Typing immediately replaces the selected stem while keeping `.pdf`.
        let mut edit = TextEditState::for_rename("report.pdf".into(), false);
        assert_eq!(edit.selected_text(), Some("report"));
        edit.insert_str("final");
        assert_eq!(edit.text, "final.pdf");
        assert_eq!(edit.selection_range(), None);
        assert_eq!(edit.cursor, 5);

        // Left/Right collapse selection, then step into extension.
        let mut edit = TextEditState::for_rename("report.pdf".into(), false);
        edit.move_left(false, false);
        assert_eq!((edit.cursor, edit.anchor), (0, 0));

        let mut edit = TextEditState::for_rename("report.pdf".into(), false);
        edit.move_right(false, false);
        assert_eq!((edit.cursor, edit.anchor), (6, 6));
        edit.move_right(false, false);
        assert_eq!(edit.cursor, 7);
        edit.move_right(true, false);
        assert_eq!(edit.selected_text(), Some("p"));

        // Home, End, Shift+Home, Ctrl+Left/Right, Backspace, Delete, Ctrl+A, cut.
        edit.move_home(false);
        assert_eq!(edit.cursor, 0);
        edit.move_right(false, true);
        assert_eq!(edit.cursor, 6);
        edit.delete_forward(false);
        assert_eq!(edit.text, "reportpdf");
        edit.backspace(true);
        assert_eq!(edit.text, "pdf");
        edit.move_end(false);
        edit.move_left(true, true);
        assert_eq!(edit.selected_text(), Some("pdf"));
        edit.select_all();
        assert_eq!(edit.cut_selection().as_deref(), Some("pdf"));
        assert_eq!(edit.text, "");

        // UTF-8 multibyte safety.
        let mut utf = TextEditState::for_rename("raport_ă.md".into(), false);
        assert_eq!(utf.selected_text(), Some("raport_ă"));
        utf.move_right(false, false);
        utf.move_left(false, false);
        utf.backspace(false);
        assert_eq!(utf.text, "raportă.md");
    }
}
