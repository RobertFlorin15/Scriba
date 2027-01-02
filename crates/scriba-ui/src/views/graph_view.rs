use std::cell::Cell;
use std::collections::HashSet;
use std::f32::consts::TAU;
use std::rc::Rc;

use gpui::{
    AnyElement, BorderStyle, Bounds, ContentMask, Context, Corners, Edges, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement,
    Styled, TextAlign, TextRun, canvas, div, fill, point, prelude::FluentBuilder, px, quad, size,
};
use scriba_core::{
    FileKind, GitFileState, GitRepoSnapshot, GraphScanNode, GraphSnapshot, ScribaUri, VfsEntry,
    is_archive_filename,
};

use crate::format::format_size;
use crate::state::PaneId;
use crate::theme::Theme;
use crate::views::git_panel::git_status_color;
use crate::views::workspace_view::WorkspaceView;

const ZOOM_MIN: f32 = 0.22;
const ZOOM_MAX: f32 = 3.2;
const FALLBACK_CHILD_CAP: usize = 120;

/// Renderable node inside the interactive file & folder graph.
#[derive(Clone, Debug)]
pub struct GraphNodeVis {
    pub entry: VfsEntry,
    pub depth: usize,
    pub parent_idx: Option<usize>,
    pub truncated_children: bool,
    pub is_dir: bool,
    pub child_count: usize,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub pinned: bool,
}

/// Directed parent → child edge between node indices in `GraphState::nodes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
}

/// Active pointer interaction inside Graph View.
#[derive(Clone, Copy, Debug)]
pub enum GraphDragMode {
    Pan {
        start_screen: (f32, f32),
        start_pan: (f32, f32),
        moved: bool,
    },
    Node {
        idx: usize,
        start_screen: (f32, f32),
        start_world: (f32, f32),
        moved: bool,
    },
}

/// Per-tab interactive camera, layout, and selection state for Graph View.
pub struct GraphState {
    pub root_uri: Option<ScribaUri>,
    pub nodes: Vec<GraphNodeVis>,
    pub edges: Vec<GraphEdge>,
    pub loading: bool,
    pub truncated: bool,
    pub max_depth: usize,
    pub include_files: bool,
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
    pub hovered: Option<usize>,
    pub selected: Option<usize>,
    pub drag: Option<GraphDragMode>,
    pub last_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Default for GraphState {
    fn default() -> Self {
        Self {
            root_uri: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            loading: false,
            truncated: false,
            max_depth: 2,
            include_files: true,
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
            hovered: None,
            selected: None,
            drag: None,
            last_bounds: Rc::new(Cell::new(None)),
        }
    }
}

impl GraphState {
    pub fn viewport_size(&self) -> (f32, f32) {
        if let Some(b) = self.last_bounds.get() {
            let w = f32::from(b.size.width);
            let h = f32::from(b.size.height);
            if w > 1.0 && h > 1.0 {
                return (w, h);
            }
        }
        (920.0, 580.0)
    }

    pub fn world_to_screen(&self, wx: f32, wy: f32, vw: f32, vh: f32) -> (f32, f32) {
        let sx = vw * 0.5 + (wx - self.pan_x) * self.zoom;
        let sy = vh * 0.5 + (wy - self.pan_y) * self.zoom;
        (sx, sy)
    }

    pub fn screen_to_world(&self, sx: f32, sy: f32, vw: f32, vh: f32) -> (f32, f32) {
        let z = self.zoom.max(0.01);
        let wx = self.pan_x + (sx - vw * 0.5) / z;
        let wy = self.pan_y + (sy - vh * 0.5) / z;
        (wx, wy)
    }

    /// Zooms camera by `factor`, keeping `local_cursor` fixed in world space when provided.
    pub fn zoom_at(&mut self, factor: f32, local_cursor: Option<(f32, f32)>) {
        let (vw, vh) = self.viewport_size();
        let next_zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        if (next_zoom - self.zoom).abs() < 1e-5 {
            return;
        }
        if let Some((cx, cy)) = local_cursor {
            let (wx, wy) = self.screen_to_world(cx, cy, vw, vh);
            self.zoom = next_zoom;
            self.pan_x = wx - (cx - vw * 0.5) / self.zoom;
            self.pan_y = wy - (cy - vh * 0.5) / self.zoom;
        } else {
            self.zoom = next_zoom;
        }
    }

    /// Centers and scales the camera so all nodes fit comfortably inside the pane.
    pub fn fit_to_view(&mut self) {
        if self.nodes.is_empty() {
            self.pan_x = 0.0;
            self.pan_y = 0.0;
            self.zoom = 1.0;
            return;
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for n in &self.nodes {
            min_x = min_x.min(n.x - n.radius);
            max_x = max_x.max(n.x + n.radius);
            min_y = min_y.min(n.y - n.radius);
            max_y = max_y.max(n.y + n.radius);
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            self.pan_x = 0.0;
            self.pan_y = 0.0;
            self.zoom = 1.0;
            return;
        }
        self.pan_x = (min_x + max_x) * 0.5;
        self.pan_y = (min_y + max_y) * 0.5;
        let (vw, vh) = self.viewport_size();
        let margin = 110.0;
        let avail_w = (vw - margin).max(160.0);
        let avail_h = (vh - margin).max(160.0);
        let span_w = (max_x - min_x).max(80.0);
        let span_h = (max_y - min_y).max(80.0);
        self.zoom = (avail_w / span_w).min(avail_h / span_h).clamp(0.32, 1.35);
    }

    /// Finds the topmost node hit by a pane-local cursor coordinate `(local_x, local_y)`.
    pub fn hit_test(&self, local_x: f32, local_y: f32, vw: f32, vh: f32) -> Option<usize> {
        let mut best: Option<(u8, f32, usize)> = None;
        for (idx, node) in self.nodes.iter().enumerate() {
            let (sx, sy) = self.world_to_screen(node.x, node.y, vw, vh);
            let visual_r = (node.radius * self.zoom.powf(0.55)).max(if node.depth == 0 {
                9.0
            } else {
                3.5
            });
            let pick_r = visual_r.max(7.0) + 5.0;
            let dx = local_x - sx;
            let dy = local_y - sy;
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= pick_r * pick_r {
                let priority = if idx == 0 {
                    3
                } else if self.selected == Some(idx) || self.hovered == Some(idx) {
                    2
                } else if node.is_dir {
                    1
                } else {
                    0
                };
                let replace = match best {
                    None => true,
                    Some((bp, bd, _)) => {
                        priority > bp || (priority == bp && dist_sq < bd)
                    }
                };
                if replace {
                    best = Some((priority, dist_sq, idx));
                }
            }
        }
        best.map(|(_, _, idx)| idx)
    }

    pub fn neighbor_set(&self, target: usize) -> HashSet<usize> {
        let mut set = HashSet::new();
        for e in &self.edges {
            if e.from == target {
                set.insert(e.to);
            } else if e.to == target {
                set.insert(e.from);
            }
        }
        set
    }
}

/// Synthesizes a 1-level graph snapshot from already loaded directory entries
/// (used for non-local schemes such as `github://`, `gdrive://`, `trash://`, `smb://`).
pub fn build_fallback_snapshot(
    root_uri: &ScribaUri,
    entries: &[VfsEntry],
    show_hidden: bool,
    include_files: bool,
) -> GraphSnapshot {
    let root_name = if root_uri.scheme() == "trash" {
        "Trash".into()
    } else {
        root_uri
            .file_name()
            .unwrap_or_else(|| root_uri.display_path())
    };
    let root_entry = VfsEntry {
        uri: root_uri.clone(),
        name: root_name,
        display_name: None,
        kind: FileKind::Directory,
        size: 0,
        modified: None,
        accessed: None,
        created: None,
        mime_type: None,
        icon_name: None,
        is_hidden: false,
        is_readable: true,
        is_writable: false,
        unix_mode: None,
        symlink_target: None,
        trash_orig_path: None,
        trash_deleted_at: None,
    };

    let mut filtered: Vec<VfsEntry> = entries
        .iter()
        .filter(|e| show_hidden || !e.is_hidden)
        .filter(|e| include_files || e.is_dir_like())
        .cloned()
        .collect();
    filtered.sort_by(|a, b| {
        b.is_dir_like()
            .cmp(&a.is_dir_like())
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    let truncated = filtered.len() > FALLBACK_CHILD_CAP;
    let mut nodes = Vec::with_capacity(filtered.len().min(FALLBACK_CHILD_CAP) + 1);
    nodes.push(GraphScanNode {
        entry: root_entry,
        depth: 0,
        parent_idx: None,
        truncated_children: truncated,
    });
    for entry in filtered.into_iter().take(FALLBACK_CHILD_CAP) {
        nodes.push(GraphScanNode {
            entry,
            depth: 1,
            parent_idx: Some(0),
            truncated_children: false,
        });
    }

    GraphSnapshot {
        root_uri: root_uri.clone(),
        nodes,
        truncated,
    }
}

/// Computes an immediately readable weighted radial tree layout followed by
/// bounded force-directed relaxation so nodes never overlap and clusters breathe.
pub fn build_graph_layout(snapshot: GraphSnapshot) -> (Vec<GraphNodeVis>, Vec<GraphEdge>) {
    let n = snapshot.nodes.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut edges = Vec::with_capacity(n.saturating_sub(1));
    let mut child_count = vec![0usize; n];
    for (idx, node) in snapshot.nodes.iter().enumerate() {
        if let Some(p) = node.parent_idx
            && p < idx
        {
            children[p].push(idx);
            child_count[p] += 1;
            edges.push(GraphEdge { from: p, to: idx });
        }
    }

    // Bottom-up subtree weights (valid because BFS always gives parent_idx < idx).
    let mut weight = vec![1.0f32; n];
    for idx in (0..n).rev() {
        if !children[idx].is_empty() {
            let sum: f32 = children[idx].iter().map(|&c| weight[c]).sum();
            weight[idx] = sum.max(1.0);
        }
    }

    let mut nodes: Vec<GraphNodeVis> = snapshot
        .nodes
        .into_iter()
        .enumerate()
        .map(|(idx, sn)| {
            let is_dir = sn.entry.is_dir_like();
            let cc = child_count[idx];
            let radius = if sn.depth == 0 {
                13.0
            } else if is_dir && sn.depth == 1 {
                7.8 + (cc as f32).sqrt().min(4.0)
            } else if is_dir {
                6.2
            } else {
                4.5
            };
            GraphNodeVis {
                entry: sn.entry,
                depth: sn.depth,
                parent_idx: sn.parent_idx,
                truncated_children: sn.truncated_children,
                is_dir,
                child_count: cc,
                x: 0.0,
                y: 0.0,
                radius,
                pinned: sn.depth == 0,
            }
        })
        .collect();

    // Step A: Weighted radial tree placement.
    let depth1_count = children[0].len();
    let r1_dir = (115.0 + depth1_count as f32 * 3.4).clamp(115.0, 225.0);
    let r_step = (88.0 + n as f32 * 0.45).clamp(88.0, 155.0);

    let mut stack: Vec<(usize, f32, f32)> = vec![(0, 0.0, TAU)];
    while let Some((idx, a_start, a_end)) = stack.pop() {
        let kids = &children[idx];
        if kids.is_empty() {
            continue;
        }
        let total_w: f32 = kids.iter().map(|&c| weight[c]).sum::<f32>().max(1.0);
        let span = a_end - a_start;
        let mut cursor = a_start;

        for (i, &c) in kids.iter().enumerate() {
            let wedge = span * (weight[c] / total_w);
            let mid = cursor + wedge * 0.5;
            if nodes[c].depth == 1 {
                let stagger = ((i % 3) as f32 - 1.0) * 10.0;
                let r = if nodes[c].is_dir {
                    r1_dir + stagger * 0.6
                } else {
                    (r1_dir * 0.78 + stagger).max(62.0)
                };
                nodes[c].x = r * mid.cos();
                nodes[c].y = r * mid.sin();
            } else {
                let parent_x = nodes[idx].x;
                let parent_y = nodes[idx].y;
                let stagger = ((i % 2) as f32 - 0.5) * 14.0;
                let r = (r_step * 0.85 + stagger).max(48.0);
                nodes[c].x = parent_x + r * mid.cos();
                nodes[c].y = parent_y + r * mid.sin();
            }
            stack.push((c, cursor, cursor + wedge));
            cursor += wedge;
        }
    }

    // Step B: Bounded Fruchterman-Reingold style relaxation.
    if n > 1 {
        let iterations = 55usize;
        let k_rep = 1150.0f32;
        let mut dx = vec![0.0f32; n];
        let mut dy = vec![0.0f32; n];

        for it in 0..iterations {
            dx.fill(0.0);
            dy.fill(0.0);
            let temp = 20.0 - 18.5 * (it as f32 / (iterations.saturating_sub(1).max(1)) as f32);

            // Pairwise repulsion + hard overlap separation.
            for i in 0..n {
                for j in (i + 1)..n {
                    let mut vx = nodes[i].x - nodes[j].x;
                    let mut vy = nodes[i].y - nodes[j].y;
                    let mut dist_sq = vx * vx + vy * vy;
                    if dist_sq < 0.01 {
                        // Deterministic jitter for coincident points.
                        let angle = ((i * 31 + j * 17) as f32) * 0.618;
                        vx = angle.cos() * 0.5;
                        vy = angle.sin() * 0.5;
                        dist_sq = 0.25;
                    }
                    let dist = dist_sq.sqrt();
                    let nx = vx / dist;
                    let ny = vy / dist;
                    let mut force = k_rep / (dist_sq + 48.0);
                    let min_sep = nodes[i].radius + nodes[j].radius + 16.0;
                    if dist < min_sep {
                        force += (min_sep - dist) * 0.85;
                    }
                    let fx = nx * force;
                    let fy = ny * force;
                    dx[i] += fx;
                    dy[i] += fy;
                    dx[j] -= fx;
                    dy[j] -= fy;
                }
            }

            // Edge springs.
            for e in &edges {
                let vx = nodes[e.to].x - nodes[e.from].x;
                let vy = nodes[e.to].y - nodes[e.from].y;
                let dist = (vx * vx + vy * vy).sqrt().max(0.1);
                let ideal = if e.from == 0 { 125.0 } else { 72.0 };
                let stretch = (dist - ideal) * 0.09;
                let fx = (vx / dist) * stretch;
                let fy = (vy / dist) * stretch;
                dx[e.from] += fx;
                dy[e.from] += fy;
                dx[e.to] -= fx;
                dy[e.to] -= fy;
            }

            // Gentle gravity toward origin.
            for i in 1..n {
                dx[i] -= nodes[i].x * 0.018;
                dy[i] -= nodes[i].y * 0.018;
            }

            // Integrate with cooling clamp, keeping root anchored.
            for i in 0..n {
                if nodes[i].pinned {
                    nodes[i].x = 0.0;
                    nodes[i].y = 0.0;
                    continue;
                }
                let mag = (dx[i] * dx[i] + dy[i] * dy[i]).sqrt();
                if mag > 1e-4 && mag.is_finite() {
                    let step = mag.min(temp);
                    nodes[i].x += (dx[i] / mag) * step;
                    nodes[i].y += (dy[i] / mag) * step;
                }
            }
        }
    }

    (nodes, edges)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileCategory {
    Code,
    Media,
    Archive,
    Doc,
    Other,
}

fn classify_file(name: &str) -> FileCategory {
    if is_archive_filename(name) {
        return FileCategory::Archive;
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cpp" | "cc" | "h" | "hpp" | "go"
        | "java" | "kt" | "sh" | "toml" | "json" | "yaml" | "yml" | "html" | "css" | "scss"
        | "sql" | "xml" => FileCategory::Code,
        "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif" | "bmp" | "ico" | "mp4" | "mkv"
        | "webm" | "mov" | "mp3" | "flac" | "wav" | "ogg" => FileCategory::Media,
        "md" | "txt" | "pdf" | "docx" | "doc" | "odt" | "rtf" | "csv" | "xlsx" => {
            FileCategory::Doc
        }
        _ => FileCategory::Other,
    }
}

fn node_base_color(node: &GraphNodeVis, git_snapshot: Option<&GitRepoSnapshot>, t: Theme) -> Hsla {
    if node.depth == 0 {
        return t.accent;
    }
    if node.is_dir {
        if node.depth == 1 {
            return t.accent;
        }
        let mut c = t.accent;
        c.l = if t.is_dark {
            (c.l - 0.05).max(0.40)
        } else {
            (c.l + 0.08).min(0.62)
        };
        c.s = (c.s * 0.85).min(1.0);
        return c;
    }
    if let Some(snap) = git_snapshot
        && let Some(p) = node.entry.uri.to_local_path()
        && let Some(st) = snap.entry_status(&p, false)
        && st != GitFileState::Ignored
    {
        return git_status_color(st, t);
    }
    match classify_file(&node.entry.name) {
        FileCategory::Code => t.accent_exec,
        FileCategory::Media => t.accent_symlink,
        FileCategory::Archive => t.warning,
        FileCategory::Doc => t.text_secondary,
        FileCategory::Other => t.text_muted,
    }
}

fn with_alpha(mut color: Hsla, a: f32) -> Hsla {
    color.a = a.clamp(0.0, 1.0);
    color
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn relative_display_path(root_uri: &ScribaUri, entry: &VfsEntry) -> String {
    if let (Some(root_p), Some(entry_p)) = (root_uri.to_local_path(), entry.uri.to_local_path())
        && let Ok(rel) = entry_p.strip_prefix(&root_p)
    {
        let text = rel.to_string_lossy();
        if text.is_empty() {
            return entry.name.clone();
        }
        return text.into_owned();
    }
    entry.name.clone()
}

struct GraphPaintData {
    nodes: Vec<GraphNodeVis>,
    edges: Vec<GraphEdge>,
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
    hovered: Option<usize>,
    selected: Option<usize>,
    filter_query: String,
    node_colors: Vec<Hsla>,
    theme: Theme,
    last_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// Renders the interactive file & folder graph view for `pane_id`.
pub fn render_graph(
    view: &WorkspaceView,
    pane_id: PaneId,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let t = view.theme;
    let mono = view.services.mono_font.clone();
    let tab = view.pane_state(pane_id).tab();
    let g = &tab.graph;
    let node_count = g.nodes.len();
    let loading = g.loading;
    let truncated = g.truncated;
    let max_depth = g.max_depth;
    let include_files = g.include_files;
    let zoom_pct = (g.zoom * 100.0).round() as i32;
    let pk = pane_id.element_key();
    let root_uri = tab.uri.clone();
    let filter_query = tab.model.filter.query.trim().to_lowercase();

    let node_colors: Vec<Hsla> = g
        .nodes
        .iter()
        .map(|n| node_base_color(n, view.git_snapshot.as_ref(), t))
        .collect();

    let active_info = g
        .hovered
        .or(g.selected)
        .and_then(|idx| g.nodes.get(idx))
        .map(|n| {
            let rel = if n.depth == 0 {
                format!("{} (current folder)", n.entry.name)
            } else {
                relative_display_path(&root_uri, &n.entry)
            };
            let meta = if n.is_dir {
                if n.depth == 0 {
                    "Double-click to go up".into()
                } else if n.truncated_children {
                    "Folder (truncated) · Double-click to open".into()
                } else {
                    "Folder · Double-click to open".into()
                }
            } else {
                format!("{} · Double-click to open", format_size(n.entry.size, false))
            };
            (rel, meta)
        });

    let paint_data = GraphPaintData {
        nodes: g.nodes.clone(),
        edges: g.edges.clone(),
        pan_x: g.pan_x,
        pan_y: g.pan_y,
        zoom: g.zoom,
        hovered: g.hovered,
        selected: g.selected,
        filter_query,
        node_colors,
        theme: t,
        last_bounds: Rc::clone(&g.last_bounds),
    };

    let canvas_el = canvas(
        {
            let lb = Rc::clone(&paint_data.last_bounds);
            move |bounds, _window, _cx| {
                lb.set(Some(bounds));
            }
        },
        move |bounds, (), window, cx| {
            paint_graph_scene(bounds, &paint_data, window, cx);
        },
    )
    .size_full();

    let count_label = if loading {
        "Scanning…".to_string()
    } else if truncated {
        format!("{node_count}+ nodes")
    } else {
        format!("{node_count} nodes")
    };

    let top_left_hud = div()
        .id(SharedString::from(format!("{pk}-graph-hud-top-left")))
        .absolute()
        .left(px(12.0))
        .top(px(12.0))
        .px_2p5()
        .py_1()
        .rounded(px(8.0))
        .bg(with_alpha(t.bg_panel, 0.92))
        .border_1()
        .border_color(t.border)
        .shadow_md()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(div().text_color(t.text_muted).child("Depth"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .children([1usize, 2, 3].into_iter().map(|d| {
                    let active = max_depth == d;
                    div()
                        .id(SharedString::from(format!("{pk}-graph-depth-{d}")))
                        .w(px(22.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .font_family(mono.clone())
                        .when(active, |el| el.bg(t.accent).text_color(t.on_accent))
                        .when(!active, |el| {
                            el.text_color(t.text_secondary)
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                        })
                        .on_click(cx.listener(move |this, _ev, _w, cx| {
                            this.set_graph_depth(pane_id, d, cx);
                        }))
                        .child(d.to_string())
                })),
        )
        .child(div().w(px(1.0)).h(px(14.0)).bg(t.border))
        .child(
            div()
                .id(SharedString::from(format!("{pk}-graph-toggle-files")))
                .h(px(20.0))
                .px_2()
                .rounded(px(4.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .when(include_files, |el| {
                    el.bg(t.bg_selected).text_color(t.text_primary)
                })
                .when(!include_files, |el| {
                    el.text_color(t.text_muted)
                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                })
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.toggle_graph_files(pane_id, cx);
                }))
                .child("Files"),
        )
        .child(div().w(px(1.0)).h(px(14.0)).bg(t.border))
        .child(
            div()
                .font_family(mono.clone())
                .text_color(if loading { t.accent } else { t.text_muted })
                .child(count_label),
        );

    let top_right_legend = div()
        .id(SharedString::from(format!("{pk}-graph-hud-legend")))
        .absolute()
        .right(px(12.0))
        .top(px(12.0))
        .px_2p5()
        .py_1()
        .rounded(px(8.0))
        .bg(with_alpha(t.bg_panel, 0.88))
        .border_1()
        .border_color(t.border)
        .flex()
        .items_center()
        .gap_3()
        .text_xs()
        .text_color(t.text_secondary)
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(legend_dot("Folder", t.accent))
        .child(legend_dot("Code", t.accent_exec))
        .child(legend_dot("Media", t.accent_symlink))
        .child(legend_dot("Archive", t.warning));

    let bottom_right_hud = div()
        .id(SharedString::from(format!("{pk}-graph-hud-zoom")))
        .absolute()
        .right(px(12.0))
        .bottom(px(12.0))
        .px_1p5()
        .py_1()
        .rounded(px(8.0))
        .bg(with_alpha(t.bg_panel, 0.92))
        .border_1()
        .border_color(t.border)
        .shadow_md()
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .id(SharedString::from(format!("{pk}-graph-zoom-out")))
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.zoom_graph(pane_id, 1.0 / 1.2, None, cx);
                }))
                .child("−"),
        )
        .child(
            div()
                .w(px(42.0))
                .text_center()
                .font_family(mono.clone())
                .text_color(t.text_secondary)
                .child(format!("{zoom_pct}%")),
        )
        .child(
            div()
                .id(SharedString::from(format!("{pk}-graph-zoom-in")))
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.zoom_graph(pane_id, 1.2, None, cx);
                }))
                .child("+"),
        )
        .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(t.border))
        .child(
            div()
                .id(SharedString::from(format!("{pk}-graph-zoom-fit")))
                .h(px(22.0))
                .px_2()
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(t.text_secondary)
                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                .on_click(cx.listener(move |this, _ev, _w, cx| {
                    this.fit_graph_view(pane_id, cx);
                }))
                .child("Fit"),
        );

    let bottom_left_info = active_info.map(|(rel, meta)| {
        div()
            .id(SharedString::from(format!("{pk}-graph-hud-info")))
            .absolute()
            .left(px(12.0))
            .bottom(px(12.0))
            .max_w(px(420.0))
            .px_2p5()
            .py_1p5()
            .rounded(px(8.0))
            .bg(with_alpha(t.bg_panel, 0.92))
            .border_1()
            .border_color(t.border)
            .shadow_md()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_ev, _w, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(rel),
            )
            .child(
                div()
                    .font_family(mono)
                    .text_size(px(10.5))
                    .text_color(t.text_muted)
                    .child(meta),
            )
    });

    div()
        .id(SharedString::from(format!("{}-graph", pane_id.element_key())))
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(t.bg_canvas)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.dismiss_transient_inputs();
                this.active_pane = pane_id;
                this.on_graph_mouse_down(pane_id, ev, window, cx);
                cx.stop_propagation();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                let hit = {
                    let tab = this.pane_state_mut(pane_id).tab_mut();
                    let hit_pair = tab.graph.last_bounds.get().and_then(|b| {
                        let lx = f32::from(ev.position.x) - f32::from(b.origin.x);
                        let ly = f32::from(ev.position.y) - f32::from(b.origin.y);
                        let idx = tab
                            .graph
                            .hit_test(lx, ly, f32::from(b.size.width), f32::from(b.size.height))?;
                        let node = tab.graph.nodes.get(idx)?;
                        Some((idx, node.depth, node.entry.clone()))
                    });
                    if let Some((idx, depth, ref entry)) = hit_pair
                        && depth > 0
                    {
                        tab.graph.selected = Some(idx);
                        if depth == 1 {
                            tab.model.select_uris(
                                std::slice::from_ref(&entry.uri),
                                Some(&entry.uri),
                            );
                        } else {
                            tab.model.clear_selection();
                        }
                        Some(entry.clone())
                    } else {
                        None
                    }
                };
                if let Some(entry) = hit {
                    this.open_item_entry_context_menu(pane_id, entry, ev.position, cx);
                } else {
                    this.open_background_context_menu(pane_id, ev.position, cx);
                }
                cx.stop_propagation();
            }),
        )
        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _w, cx| {
            this.on_graph_mouse_move(pane_id, ev, cx);
        }))
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _w, cx| {
            let delta_y = match ev.delta {
                ScrollDelta::Lines(p) => p.y,
                ScrollDelta::Pixels(p) => f32::from(p.y) / 28.0,
            };
            if delta_y.abs() > 0.001 {
                let factor = (1.12f32).powf(delta_y.clamp(-3.0, 3.0));
                this.zoom_graph(pane_id, factor, Some(ev.position), cx);
            }
            cx.stop_propagation();
        }))
        .child(canvas_el)
        .child(top_left_hud)
        .child(top_right_legend)
        .child(bottom_right_hud)
        .when_some(bottom_left_info, |el, info| el.child(info))
        .into_any_element()
}

fn legend_dot(label: &'static str, color: Hsla) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(color))
        .child(label)
        .into_any_element()
}

fn paint_graph_scene(
    bounds: Bounds<Pixels>,
    data: &GraphPaintData,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let vw = f32::from(bounds.size.width);
    let vh = f32::from(bounds.size.height);
    if vw <= 1.0 || vh <= 1.0 {
        return;
    }
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let t = data.theme;
    let zoom = data.zoom;
    let to_win = |wx: f32, wy: f32| -> (f32, f32) {
        let sx = ox + vw * 0.5 + (wx - data.pan_x) * zoom;
        let sy = oy + vh * 0.5 + (wy - data.pan_y) * zoom;
        (sx, sy)
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Layer 1: subtle world-aligned dot grid.
        if zoom >= 0.45 {
            let spacing = (32.0 * zoom).max(16.0);
            let start_wx = ((data.pan_x - vw * 0.5 / zoom) / 32.0).floor() * 32.0;
            let end_wx = data.pan_x + vw * 0.5 / zoom + 32.0;
            let start_wy = ((data.pan_y - vh * 0.5 / zoom) / 32.0).floor() * 32.0;
            let end_wy = data.pan_y + vh * 0.5 / zoom + 32.0;
            let cols = ((end_wx - start_wx) / 32.0).ceil() as usize;
            let rows = ((end_wy - start_wy) / 32.0).ceil() as usize;
            if cols.saturating_mul(rows) <= 3_500 && spacing >= 16.0 {
                let dot_color = with_alpha(t.text_muted, if t.is_dark { 0.11 } else { 0.14 });
                let mut wy = start_wy;
                while wy <= end_wy {
                    let mut wx = start_wx;
                    while wx <= end_wx {
                        let (sx, sy) = to_win(wx, wy);
                        window.paint_quad(fill(
                            Bounds::new(point(px(sx - 0.75), px(sy - 0.75)), size(px(1.5), px(1.5))),
                            dot_color,
                        ));
                        wx += 32.0;
                    }
                    wy += 32.0;
                }
            }
        }

        let n = data.nodes.len();
        if n == 0 {
            return;
        }

        // Compute filter matches and focus neighborhood.
        let filter_tokens: Vec<&str> = data
            .filter_query
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .collect();
        let has_filter = !filter_tokens.is_empty();
        let matched: Vec<bool> = if has_filter {
            data.nodes
                .iter()
                .map(|node| {
                    let lower = node.entry.name.to_lowercase();
                    filter_tokens.iter().all(|tok| lower.contains(tok))
                })
                .collect()
        } else {
            vec![false; n]
        };

        let focus = data.hovered.or(data.selected);
        let mut neighbors = HashSet::new();
        if let Some(f) = focus {
            for e in &data.edges {
                if e.from == f {
                    neighbors.insert(e.to);
                } else if e.to == f {
                    neighbors.insert(e.from);
                }
            }
        }

        let screen_pts: Vec<(f32, f32)> = data.nodes.iter().map(|nd| to_win(nd.x, nd.y)).collect();

        // Layer 2: batched edges.
        let mut dim_builder = PathBuilder::stroke(px(1.0));
        let mut normal_builder = PathBuilder::stroke(px(1.15));
        let mut hi_builder = PathBuilder::stroke(px(1.85));
        let mut has_dim = false;
        let mut has_normal = false;
        let mut has_hi = false;

        for e in &data.edges {
            if e.from >= n || e.to >= n {
                continue;
            }
            let (x0, y0) = screen_pts[e.from];
            let (x1, y1) = screen_pts[e.to];
            let is_focus_edge = focus.is_some_and(|f| e.from == f || e.to == f);
            let is_filter_edge = has_filter && (matched[e.from] || matched[e.to]);
            if is_focus_edge {
                hi_builder.move_to(point(px(x0), px(y0)));
                hi_builder.line_to(point(px(x1), px(y1)));
                has_hi = true;
            } else if focus.is_some() || (has_filter && !is_filter_edge) {
                dim_builder.move_to(point(px(x0), px(y0)));
                dim_builder.line_to(point(px(x1), px(y1)));
                has_dim = true;
            } else {
                normal_builder.move_to(point(px(x0), px(y0)));
                normal_builder.line_to(point(px(x1), px(y1)));
                has_normal = true;
            }
        }

        if has_dim && let Ok(path) = dim_builder.build() {
            window.paint_path(path, with_alpha(t.border, if t.is_dark { 0.16 } else { 0.22 }));
        }
        if has_normal && let Ok(path) = normal_builder.build() {
            window.paint_path(path, with_alpha(t.border, if t.is_dark { 0.58 } else { 0.65 }));
        }
        if has_hi && let Ok(path) = hi_builder.build() {
            window.paint_path(path, with_alpha(t.accent, 0.88));
        }

        // Layer 3: circular nodes & glow rings.
        let cull_pad = 60.0;
        for (i, node) in data.nodes.iter().enumerate() {
            let (sx, sy) = screen_pts[i];
            if sx < ox - cull_pad
                || sx > ox + vw + cull_pad
                || sy < oy - cull_pad
                || sy > oy + vh + cull_pad
            {
                continue;
            }
            let r = (node.radius * zoom.powf(0.55)).max(if node.depth == 0 { 9.0 } else { 3.5 });
            let is_hov = data.hovered == Some(i);
            let is_sel = data.selected == Some(i);
            let is_focus_rel = focus.is_none_or(|f| f == i || neighbors.contains(&i));
            let is_match = has_filter && matched[i];
            let dim = (focus.is_some() && !is_focus_rel && !is_match)
                || (has_filter && !is_match && node.depth != 0 && !is_hov && !is_sel);

            let base = data.node_colors.get(i).copied().unwrap_or(t.text_muted);
            let fill_color = if dim { with_alpha(base, 0.22) } else { base };

            if node.depth == 0 || is_hov || is_sel || is_match {
                let halo_r = r + if is_hov || is_sel { 6.5 } else { 5.0 };
                let halo_alpha = if is_hov || is_sel {
                    0.26
                } else if node.depth == 0 {
                    0.18
                } else {
                    0.20
                };
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(sx - halo_r), px(sy - halo_r)),
                        size(px(halo_r * 2.0), px(halo_r * 2.0)),
                    ),
                    with_alpha(if is_match { t.accent } else { base }, halo_alpha),
                ).corner_radii(Corners::all(px(halo_r))));
            }

            if node.truncated_children && node.depth > 0 {
                let ring_r = r + 2.8;
                window.paint_quad(quad(
                    Bounds::new(
                        point(px(sx - ring_r), px(sy - ring_r)),
                        size(px(ring_r * 2.0), px(ring_r * 2.0)),
                    ),
                    Corners::all(px(ring_r)),
                    gpui::transparent_black(),
                    Edges::all(px(1.0)),
                    with_alpha(base, if dim { 0.14 } else { 0.42 }),
                    BorderStyle::Solid,
                ));
            }

            let border_w = if node.depth == 0 || is_sel || is_hov {
                1.5
            } else {
                0.75
            };
            let border_c = if node.depth == 0 || is_sel || is_hov {
                t.border_focused
            } else {
                with_alpha(t.bg_canvas, if dim { 0.25 } else { 0.75 })
            };
            window.paint_quad(quad(
                Bounds::new(point(px(sx - r), px(sy - r)), size(px(r * 2.0), px(r * 2.0))),
                Corners::all(px(r)),
                fill_color,
                Edges::all(px(border_w)),
                border_c,
                BorderStyle::Solid,
            ));
        }

        // Layer 4: smart LOD labels.
        let font = window.text_style().font();
        for (i, node) in data.nodes.iter().enumerate() {
            let (sx, sy) = screen_pts[i];
            if sx < ox - 90.0 || sx > ox + vw + 90.0 || sy < oy - 50.0 || sy > oy + vh + 50.0 {
                continue;
            }
            let is_hov = data.hovered == Some(i);
            let is_sel = data.selected == Some(i);
            let is_neighbor_of_hov = data.hovered.is_some() && neighbors.contains(&i);
            let is_match = has_filter && matched[i];
            let show_label = node.depth == 0
                || is_hov
                || is_sel
                || is_neighbor_of_hov
                || is_match
                || (node.depth == 1 && zoom >= 0.55)
                || (node.is_dir && node.depth == 2 && zoom >= 0.80)
                || zoom >= 1.12;
            if !show_label {
                continue;
            }

            let max_chars = if node.depth == 0 || is_hov || is_sel {
                38
            } else {
                22
            };
            let text = SharedString::from(truncate_label(&node.entry.name, max_chars));
            let font_size = if node.depth == 0 {
                px(12.0)
            } else if is_hov || is_sel || node.is_dir {
                px(11.0)
            } else {
                px(10.0)
            };
            let is_focus_rel = focus.is_none_or(|f| f == i || neighbors.contains(&i));
            let dim = (focus.is_some() && !is_focus_rel && !is_match)
                || (has_filter && !is_match && node.depth != 0 && !is_hov && !is_sel);
            let text_color = if node.depth == 0 || is_hov || is_sel || is_match {
                t.text_primary
            } else if dim {
                with_alpha(t.text_muted, 0.25)
            } else if node.is_dir {
                t.text_secondary
            } else {
                t.text_muted
            };

            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: text_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(text, font_size, &[run], None);
            let r = (node.radius * zoom.powf(0.55)).max(if node.depth == 0 { 9.0 } else { 3.5 });
            let lw = f32::from(shaped.width);
            let line_h = px(f32::from(font_size) + 4.0);
            let tx = sx - lw * 0.5;
            let ty = sy + r + 4.0;

            if node.depth == 0 || is_hov || is_sel || is_match {
                let pad_x = 5.0;
                let pad_y = 1.5;
                window.paint_quad(
                    quad(
                        Bounds::new(
                            point(px(tx - pad_x), px(ty - pad_y)),
                            size(px(lw + pad_x * 2.0), line_h + px(pad_y * 2.0)),
                        ),
                        Corners::all(px(4.0)),
                        with_alpha(t.bg_panel, 0.88),
                        Edges::all(px(if is_hov || is_sel { 1.0 } else { 0.0 })),
                        with_alpha(t.border_focused, 0.65),
                        BorderStyle::Solid,
                    ),
                );
            }

            let _ = shaped.paint(
                point(px(tx), px(ty)),
                line_h,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn mk_entry(name: &str, is_dir: bool) -> VfsEntry {
        let p = format!("/tmp/graph-test/{name}");
        VfsEntry {
            uri: ScribaUri::from_local_path(Path::new(&p)),
            name: name.into(),
            display_name: None,
            kind: if is_dir {
                FileKind::Directory
            } else {
                FileKind::File
            },
            size: if is_dir { 0 } else { 128 },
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
    fn radial_and_relaxation_layout_is_finite_and_anchored_at_origin() {
        let root_uri = ScribaUri::from_local_path(Path::new("/tmp/graph-test"));
        let snapshot = GraphSnapshot {
            root_uri,
            nodes: vec![
                GraphScanNode {
                    entry: mk_entry("root", true),
                    depth: 0,
                    parent_idx: None,
                    truncated_children: false,
                },
                GraphScanNode {
                    entry: mk_entry("docs", true),
                    depth: 1,
                    parent_idx: Some(0),
                    truncated_children: false,
                },
                GraphScanNode {
                    entry: mk_entry("src", true),
                    depth: 1,
                    parent_idx: Some(0),
                    truncated_children: false,
                },
                GraphScanNode {
                    entry: mk_entry("README.md", false),
                    depth: 1,
                    parent_idx: Some(0),
                    truncated_children: false,
                },
                GraphScanNode {
                    entry: mk_entry("main.rs", false),
                    depth: 2,
                    parent_idx: Some(2),
                    truncated_children: false,
                },
                GraphScanNode {
                    entry: mk_entry("lib.rs", false),
                    depth: 2,
                    parent_idx: Some(2),
                    truncated_children: false,
                },
            ],
            truncated: false,
        };

        let (nodes, edges) = build_graph_layout(snapshot);
        assert_eq!(nodes.len(), 6);
        assert_eq!(edges.len(), 5);
        assert_eq!((nodes[0].x, nodes[0].y), (0.0, 0.0));
        for n in &nodes {
            assert!(n.x.is_finite() && n.y.is_finite());
        }
        for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                let d = ((nodes[i].x - nodes[j].x).powi(2) + (nodes[i].y - nodes[j].y).powi(2))
                    .sqrt();
                assert!(
                    d > nodes[i].radius + nodes[j].radius,
                    "nodes {i} and {j} overlap: dist={d}"
                );
            }
        }
    }

    #[test]
    fn camera_screen_world_roundtrip_and_cursor_zoom() {
        let mut g = GraphState {
            pan_x: 24.0,
            pan_y: -18.0,
            zoom: 1.25,
            ..Default::default()
        };
        g.last_bounds.set(Some(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(800.0), px(600.0)),
        )));

        let (sx, sy) = g.world_to_screen(105.0, -42.0, 800.0, 600.0);
        let (wx, wy) = g.screen_to_world(sx, sy, 800.0, 600.0);
        assert!((wx - 105.0).abs() < 1e-3);
        assert!((wy - (-42.0)).abs() < 1e-3);

        let cursor = (250.0, 410.0);
        let before = g.screen_to_world(cursor.0, cursor.1, 800.0, 600.0);
        g.zoom_at(1.5, Some(cursor));
        let after = g.screen_to_world(cursor.0, cursor.1, 800.0, 600.0);
        assert!((before.0 - after.0).abs() < 1e-2);
        assert!((before.1 - after.1).abs() < 1e-2);
    }

    #[test]
    fn hit_test_finds_clicked_node_and_misses_empty_space() {
        let mut g = GraphState::default();
        g.nodes.push(GraphNodeVis {
            entry: mk_entry("root", true),
            depth: 0,
            parent_idx: None,
            truncated_children: false,
            is_dir: true,
            child_count: 1,
            x: 0.0,
            y: 0.0,
            radius: 13.0,
            pinned: true,
        });
        g.nodes.push(GraphNodeVis {
            entry: mk_entry("child.rs", false),
            depth: 1,
            parent_idx: Some(0),
            truncated_children: false,
            is_dir: false,
            child_count: 0,
            x: 120.0,
            y: 0.0,
            radius: 5.0,
            pinned: false,
        });

        assert_eq!(g.hit_test(400.0, 300.0, 800.0, 600.0), Some(0));
        assert_eq!(g.hit_test(520.0, 300.0, 800.0, 600.0), Some(1));
        assert_eq!(g.hit_test(50.0, 50.0, 800.0, 600.0), None);
    }

    #[test]
    fn hit_test_matches_visual_radius_when_zoomed_out() {
        let mut g = GraphState {
            zoom: 0.35,
            ..Default::default()
        };
        g.nodes.push(GraphNodeVis {
            entry: mk_entry("root", true),
            depth: 0,
            parent_idx: None,
            truncated_children: false,
            is_dir: true,
            child_count: 0,
            x: 0.0,
            y: 0.0,
            radius: 13.0,
            pinned: true,
        });
        let visual_r = (13.0_f32 * g.zoom.powf(0.55)).max(9.0);
        // Clicking near the rendered edge (well inside visual_r + 5.0, outside naive 13*0.35) hits node 0.
        assert_eq!(g.hit_test(400.0 + visual_r + 2.0, 300.0, 800.0, 600.0), Some(0));
        assert_eq!(g.hit_test(400.0 + visual_r + 9.0, 300.0, 800.0, 600.0), None);
    }
}
