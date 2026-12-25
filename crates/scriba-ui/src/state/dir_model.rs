use std::sync::Arc;

use scriba_core::{FilterSpec, ScribaUri, SortDirection, SortField, SortSpec, VfsEntry};

/// Holds directory entries immutably alongside a sorted/filtered index permutation.
#[derive(Clone, Debug)]
pub struct DirModel {
    pub entries: Arc<Vec<VfsEntry>>,
    pub visible_indices: Vec<usize>,
    pub sort: SortSpec,
    pub filter: FilterSpec,
    pub selected_row: Option<usize>,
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

    /// Returns the currently selected entry, if any.
    pub fn selected_entry(&self) -> Option<&VfsEntry> {
        self.selected_row.and_then(|row| self.entry_at(row))
    }

    /// Returns the URI of the currently selected entry, if any.
    pub fn selected_uri(&self) -> Option<ScribaUri> {
        self.selected_entry().map(|e| e.uri.clone())
    }

    /// Selects a row by URI after a re-sort, reload, or filter update.
    pub fn select_uri(&mut self, uri: &ScribaUri) {
        self.selected_row = self.visible_indices.iter().position(|&ix| {
            self.entries
                .get(ix)
                .is_some_and(|entry| &entry.uri == uri)
        });
        if self.selected_row.is_none() && !self.visible_indices.is_empty() {
            self.selected_row = Some(0);
        }
    }

    /// Ensures `selected_row` remains within bounds of `visible_indices`.
    pub fn clamp_selection(&mut self) {
        if self.visible_indices.is_empty() {
            self.selected_row = None;
        } else {
            let max = self.visible_indices.len() - 1;
            self.selected_row = Some(self.selected_row.unwrap_or(0).min(max));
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
