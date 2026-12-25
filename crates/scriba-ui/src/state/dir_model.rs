use std::collections::HashSet;
use std::sync::Arc;

use scriba_core::{FilterSpec, ScribaUri, SortDirection, SortField, SortSpec, VfsEntry};

/// Holds directory entries immutably alongside a sorted/filtered index permutation
/// and multi-selection state.
#[derive(Clone, Debug)]
pub struct DirModel {
    pub entries: Arc<Vec<VfsEntry>>,
    pub visible_indices: Vec<usize>,
    pub sort: SortSpec,
    pub filter: FilterSpec,
    /// Primary cursor row used for keyboard navigation and range selection.
    pub selected_row: Option<usize>,
    /// Multi-selection set (row indices in `visible_indices`).
    pub selected_rows: HashSet<usize>,
    /// Anchor row for `Shift+Click` / `Shift+Arrow` range selection.
    pub selection_anchor: Option<usize>,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for DirModel {
    fn default() -> Self {
        Self {
            entries: Arc::new(Vec::new()),
            visible_indices: Vec::new(),
            sort: SortSpec::default(),
            filter: FilterSpec::default(),
            selected_row: None,
            selected_rows: HashSet::new(),
            selection_anchor: None,
            loading: false,
            error: None,
        }
    }
}

impl DirModel {
    /// Returns the entry displayed at virtualized row index `row`.
    pub fn entry_at(&self, row: usize) -> Option<&VfsEntry> {
        let &entry_ix = self.visible_indices.get(row)?;
        self.entries.get(entry_ix)
    }

    /// Returns the primary cursor entry, if any.
    pub fn selected_entry(&self) -> Option<&VfsEntry> {
        self.selected_row.and_then(|row| self.entry_at(row))
    }

    /// Returns the URI of the primary cursor entry, if any.
    pub fn selected_uri(&self) -> Option<ScribaUri> {
        self.selected_entry().map(|e| e.uri.clone())
    }

    /// Returns all selected URIs (falling back to the cursor row if multi-set is empty).
    pub fn selected_uris(&self) -> Vec<ScribaUri> {
        if !self.selected_rows.is_empty() {
            let mut rows: Vec<usize> = self.selected_rows.iter().copied().collect();
            rows.sort_unstable();
            return rows
                .into_iter()
                .filter_map(|r| self.entry_at(r).map(|e| e.uri.clone()))
                .collect();
        }
        self.selected_uri().into_iter().collect()
    }

    /// Returns `true` if `row` is selected.
    pub fn is_selected(&self, row: usize) -> bool {
        self.selected_rows.contains(&row) || self.selected_row == Some(row)
    }

    /// Clears all selection state (empty canvas click).
    pub fn clear_selection(&mut self) {
        self.selected_row = None;
        self.selected_rows.clear();
        self.selection_anchor = None;
    }

    /// Returns `true` if any row or cursor is currently selected.
    pub fn has_selection(&self) -> bool {
        self.selected_row.is_some() || !self.selected_rows.is_empty()
    }

    /// Replaces the full multi-selection set and primary cursor (used by rubber-band drag).
    pub fn set_selection(&mut self, rows: HashSet<usize>, primary: Option<usize>) {
        self.selected_rows = rows;
        self.selected_row = primary;
        self.selection_anchor = primary;
    }

    /// Replaces selection with a single row.
    pub fn select_single(&mut self, row: usize) {
        self.selected_row = Some(row);
        self.selection_anchor = Some(row);
        self.selected_rows.clear();
        self.selected_rows.insert(row);
    }

    /// Toggles `row` inside the multi-selection set.
    pub fn toggle_row(&mut self, row: usize) {
        self.selected_row = Some(row);
        self.selection_anchor = Some(row);
        if !self.selected_rows.remove(&row) {
            self.selected_rows.insert(row);
        }
    }

    /// Extends selection from `selection_anchor` to `row`.
    pub fn select_range_to(&mut self, row: usize) {
        let anchor = self.selection_anchor.unwrap_or(row);
        let (lo, hi) = if anchor <= row {
            (anchor, row)
        } else {
            (row, anchor)
        };
        self.selected_rows.clear();
        for ix in lo..=hi {
            self.selected_rows.insert(ix);
        }
        self.selected_row = Some(row);
        self.selection_anchor = Some(anchor);
    }

    /// Selects every visible entry.
    pub fn select_all(&mut self) {
        self.selected_rows.clear();
        for ix in 0..self.visible_indices.len() {
            self.selected_rows.insert(ix);
        }
        if !self.visible_indices.is_empty() && self.selected_row.is_none() {
            self.selected_row = Some(0);
        }
    }

    /// Selects a row by URI after a re-sort, reload, or filter update.
    pub fn select_uri(&mut self, uri: &ScribaUri) {
        let found = self.visible_indices.iter().position(|&ix| {
            self.entries
                .get(ix)
                .is_some_and(|entry| &entry.uri == uri)
        });
        if let Some(row) = found {
            self.select_single(row);
        } else {
            self.clamp_selection();
        }
    }

    /// Ensures `selected_row` and `selected_rows` remain within bounds of `visible_indices`.
    pub fn clamp_selection(&mut self) {
        let len = self.visible_indices.len();
        self.selected_rows.retain(|&ix| ix < len);
        if len == 0 {
            self.selected_row = None;
            self.selection_anchor = None;
        } else if let Some(row) = self.selected_row {
            let clamped = row.min(len - 1);
            self.selected_row = Some(clamped);
            if self.selected_rows.is_empty() {
                self.selected_rows.insert(clamped);
            }
        }
    }

    /// Toggles sort direction when clicking the active column, or switches field.
    pub fn set_sort_field(&mut self, field: SortField) {
        if self.sort.field == field {
            self.sort.direction = self.sort.direction.toggle();
        } else {
            self.sort.field = field;
            self.sort.direction = match field {
                SortField::Size | SortField::Modified => SortDirection::Descending,
                SortField::Name | SortField::Kind => SortDirection::Ascending,
            };
        }
    }
}
