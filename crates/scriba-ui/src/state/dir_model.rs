use std::collections::HashSet;
use std::sync::Arc;

use scriba_core::{FilterSpec, ScribaUri, SortDirection, SortField, SortSpec, VfsEntry};

/// Holds directory entries immutably alongside a sorted/filtered index permutation
/// and multi-selection state.
#[derive(Clone, Debug)]
pub struct DirModel {
    pub entries: Arc<Vec<VfsEntry>>,
    /// Matches streamed from recursive subfolder search (indices `>= entries.len()`).
    pub search_entries: Arc<Vec<VfsEntry>>,
    /// `true` while a background recursive subfolder search is running.
    pub searching: bool,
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
            search_entries: Arc::new(Vec::new()),
            searching: false,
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
    /// Resolves a unified visible index across `entries` (current folder)
    /// and `search_entries` (recursive subfolder matches).
    pub fn entry_by_visible_ix(&self, ix: usize) -> Option<&VfsEntry> {
        if ix < self.entries.len() {
            self.entries.get(ix)
        } else {
            self.search_entries.get(ix - self.entries.len())
        }
    }

    /// Clears streamed recursive subfolder search results and status.
    pub fn clear_search_results(&mut self) {
        self.search_entries = Arc::new(Vec::new());
        self.searching = false;
    }

    /// Returns the entry displayed at virtualized row index `row`.
    pub fn entry_at(&self, row: usize) -> Option<&VfsEntry> {
        let &entry_ix = self.visible_indices.get(row)?;
        self.entry_by_visible_ix(entry_ix)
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
            self.entry_by_visible_ix(ix)
                .is_some_and(|entry| &entry.uri == uri)
        });
        if let Some(row) = found {
            self.select_single(row);
        } else {
            self.clear_selection();
        }
    }

    /// Remaps multi-selection by URI after a re-sort or same-directory reload,
    /// clearing selection completely if none of the URIs remain visible.
    pub fn select_uris(&mut self, uris: &[ScribaUri], primary: Option<&ScribaUri>) {
        let wanted: HashSet<&ScribaUri> = uris.iter().collect();
        let mut matched = HashSet::new();
        let mut primary_row = None;

        for (row, &entry_ix) in self.visible_indices.iter().enumerate() {
            if let Some(entry) = self.entry_by_visible_ix(entry_ix)
                && wanted.contains(&entry.uri)
            {
                matched.insert(row);
                if primary == Some(&entry.uri) {
                    primary_row = Some(row);
                }
            }
        }

        if matched.is_empty() {
            self.clear_selection();
        } else {
            let primary_row = primary_row.or_else(|| matched.iter().min().copied());
            self.set_selection(matched, primary_row);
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

    /// Sets an explicit sort field and direction (e.g. A–Z, Z–A, Last/First Modified).
    pub fn set_sort_spec(&mut self, field: SortField, direction: SortDirection) {
        self.sort.field = field;
        self.sort.direction = direction;
    }

    /// Toggles whether folders are grouped before files.
    pub fn toggle_directories_first(&mut self) {
        self.sort.directories_first = !self.sort.directories_first;
    }
}

/// Short human-readable label for the active sort specification.
pub fn sort_spec_label(sort: SortSpec) -> &'static str {
    match (sort.field, sort.direction) {
        (SortField::Name, SortDirection::Ascending) => "A–Z",
        (SortField::Name, SortDirection::Descending) => "Z–A",
        (SortField::Modified, SortDirection::Descending) => "Last Modified",
        (SortField::Modified, SortDirection::Ascending) => "First Modified",
        (SortField::Size, SortDirection::Descending) => "Size ↓",
        (SortField::Size, SortDirection::Ascending) => "Size ↑",
        (SortField::Kind, SortDirection::Ascending) => "Type",
        (SortField::Kind, SortDirection::Descending) => "Type ↓",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use scriba_core::{FileKind, ScribaUri, VfsEntry};

    use super::DirModel;

    fn make_entry(path: &str, name: &str) -> VfsEntry {
        VfsEntry {
            uri: ScribaUri::from_local_path(Path::new(path)),
            name: name.to_string(),
            display_name: None,
            kind: FileKind::File,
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
    fn clear_selection_prevents_stale_indices_across_directory_change() {
        let mut model = DirModel {
            entries: Arc::new(vec![
                make_entry("/home/user/Downloads/a.txt", "a.txt"),
                make_entry("/home/user/Downloads/b.txt", "b.txt"),
                make_entry("/home/user/Downloads/c.txt", "c.txt"),
            ]),
            visible_indices: vec![0, 1, 2],
            ..Default::default()
        };
        model.select_single(0);
        model.toggle_row(2);
        assert!(model.has_selection());
        assert_eq!(model.selected_rows.len(), 2);

        model.clear_selection();
        model.entries = Arc::new(vec![
            make_entry("/home/user/Documents/x.pdf", "x.pdf"),
            make_entry("/home/user/Documents/y.pdf", "y.pdf"),
            make_entry("/home/user/Documents/z.pdf", "z.pdf"),
        ]);
        model.visible_indices = vec![0, 1, 2];
        model.clamp_selection();

        assert!(!model.has_selection());
        assert!(model.selected_row.is_none());
        assert!(model.selected_rows.is_empty());
    }

    #[test]
    fn select_uris_remaps_multi_selection_and_clears_missing() {
        let u1 = ScribaUri::from_local_path(Path::new("/home/user/Downloads/a.txt"));
        let u2 = ScribaUri::from_local_path(Path::new("/home/user/Downloads/b.txt"));
        let u3 = ScribaUri::from_local_path(Path::new("/home/user/Downloads/c.txt"));
        let other = ScribaUri::from_local_path(Path::new("/home/user/Documents/x.pdf"));

        let mut model = DirModel {
            entries: Arc::new(vec![
                make_entry("/home/user/Downloads/a.txt", "a.txt"),
                make_entry("/home/user/Downloads/b.txt", "b.txt"),
                make_entry("/home/user/Downloads/c.txt", "c.txt"),
            ]),
            visible_indices: vec![2, 1, 0],
            ..Default::default()
        };

        model.select_uris(&[u1.clone(), u3.clone()], Some(&u3));
        assert!(model.is_selected(0));
        assert!(!model.is_selected(1));
        assert!(model.is_selected(2));
        assert_eq!(model.selected_row, Some(0));

        model.select_uris(&[other], None);
        assert!(!model.has_selection());
        assert!(model.selected_row.is_none());
        assert!(model.selected_rows.is_empty());
        assert!(!model.selected_uris().contains(&u2));
    }

    #[test]
    fn default_sort_and_helpers() {
        use scriba_core::{SortDirection, SortField, SortSpec};

        let mut model = DirModel::default();
        assert_eq!(
            model.sort,
            SortSpec {
                field: SortField::Modified,
                direction: SortDirection::Descending,
                directories_first: true,
            }
        );
        assert_eq!(super::sort_spec_label(model.sort), "Last Modified");

        model.set_sort_field(SortField::Modified);
        assert_eq!(model.sort.direction, SortDirection::Ascending);
        assert_eq!(super::sort_spec_label(model.sort), "First Modified");

        model.set_sort_spec(SortField::Name, SortDirection::Ascending);
        assert_eq!(super::sort_spec_label(model.sort), "A–Z");

        model.set_sort_spec(SortField::Name, SortDirection::Descending);
        assert_eq!(super::sort_spec_label(model.sort), "Z–A");

        model.set_sort_field(SortField::Kind);
        assert_eq!(super::sort_spec_label(model.sort), "Type");

        model.toggle_directories_first();
        assert!(!model.sort.directories_first);
        model.toggle_directories_first();
        assert!(model.sort.directories_first);
    }
}
