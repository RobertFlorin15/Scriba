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

/// Active inline editing / modal input mode (suppresses Vim single-key bindings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputMode {
    None,
    PathEdit { buffer: String },
    Filter { buffer: String },
    NewFolder { buffer: String },
    NewFile { buffer: String },
    Rename { target: ScribaUri, buffer: String },
}

impl InputMode {
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn buffer_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::None => None,
            Self::PathEdit { buffer }
            | Self::Filter { buffer }
            | Self::NewFolder { buffer }
            | Self::NewFile { buffer }
            | Self::Rename { buffer, .. } => Some(buffer),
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
