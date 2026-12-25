use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::{ScribaUri, VfsEntry};

/// Column used for sorting directory entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortField {
    Name,
    Size,
    Modified,
    Kind,
}

/// Sort ordering direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Complete sort configuration for a directory tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub field: SortField,
    pub direction: SortDirection,
    pub directories_first: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            field: SortField::Name,
            direction: SortDirection::Ascending,
            directories_first: true,
        }
    }
}

/// Visibility and live-filter criteria for a directory view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterSpec {
    pub show_hidden: bool,
    pub query: String,
}

/// Computes the filtered and sorted permutation of indices into `entries`.
///
/// Designed to run on a background executor without mutating or cloning
/// `entries` on every keystroke or column header click.
pub fn compute_visible_indices(
    entries: &[VfsEntry],
    sort: &SortSpec,
    filter: &FilterSpec,
) -> Vec<usize> {
    let query_lower = filter.query.trim().to_ascii_lowercase();
    let has_query = !query_lower.is_empty();

    let mut indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            if !filter.show_hidden && entry.is_hidden {
                return false;
            }
            if has_query && !entry.name.to_ascii_lowercase().contains(&query_lower) {
                return false;
            }
            true
        })
        .map(|(ix, _)| ix)
        .collect();

    indices.sort_unstable_by(|&a_ix, &b_ix| {
        let a = &entries[a_ix];
        let b = &entries[b_ix];

        if sort.directories_first {
            let a_dir = a.is_dir_like();
            let b_dir = b.is_dir_like();
            if a_dir != b_dir {
                return if a_dir {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
        }

        let primary = match sort.field {
            SortField::Name => compare_ascii_ci(&a.name, &b.name),
            SortField::Size => a.size.cmp(&b.size),
            SortField::Modified => a.modified.cmp(&b.modified),
            SortField::Kind => a.kind.short_label().cmp(b.kind.short_label()),
        };

        let ordered = match sort.direction {
            SortDirection::Ascending => primary,
            SortDirection::Descending => primary.reverse(),
        };

        ordered.then_with(|| compare_ascii_ci(&a.name, &b.name))
    });

    indices
}

fn compare_ascii_ci(a: &str, b: &str) -> Ordering {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let min_len = a_bytes.len().min(b_bytes.len());
    for i in 0..min_len {
        let ac = a_bytes[i].to_ascii_lowercase();
        let bc = b_bytes[i].to_ascii_lowercase();
        match ac.cmp(&bc) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    a_bytes.len().cmp(&b_bytes.len()).then_with(|| a.cmp(b))
}

/// Pinned sidebar folder synchronized with `~/.config/gtk-3.0/bookmarks`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub uri: ScribaUri,
    pub label: String,
}

/// Standard XDG user directories parsed from `~/.config/user-dirs.dirs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserDirs {
    pub home: ScribaUri,
    pub desktop: Option<ScribaUri>,
    pub documents: Option<ScribaUri>,
    pub downloads: Option<ScribaUri>,
    pub music: Option<ScribaUri>,
    pub pictures: Option<ScribaUri>,
    pub videos: Option<ScribaUri>,
}

impl UserDirs {
    /// Returns the ordered `(label, uri)` places for sidebar display.
    pub fn sidebar_places(&self) -> Vec<(&'static str, ScribaUri)> {
        let mut places = vec![("Home", self.home.clone())];
        if let Some(u) = &self.desktop {
            places.push(("Desktop", u.clone()));
        }
        if let Some(u) = &self.documents {
            places.push(("Documents", u.clone()));
        }
        if let Some(u) = &self.downloads {
            places.push(("Downloads", u.clone()));
        }
        if let Some(u) = &self.music {
            places.push(("Music", u.clone()));
        }
        if let Some(u) = &self.pictures {
            places.push(("Pictures", u.clone()));
        }
        if let Some(u) = &self.videos {
            places.push(("Videos", u.clone()));
        }
        places
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::FileKind;

    fn make_entry(name: &str, kind: FileKind, size: u64, hidden: bool, secs: u64) -> VfsEntry {
        VfsEntry {
            uri: ScribaUri::from_local_path(Path::new("/tmp")).join(name),
            name: name.into(),
            display_name: None,
            kind,
            size,
            modified: Some(UNIX_EPOCH + Duration::from_secs(secs)),
            accessed: None,
            created: None,
            mime_type: None,
            icon_name: None,
            is_hidden: hidden,
            is_readable: true,
            is_writable: true,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        }
    }

    #[test]
    fn sort_dirs_first_and_filter_hidden() {
        let entries = vec![
            make_entry("zebra.txt", FileKind::File, 100, false, 10),
            make_entry("alpha", FileKind::Directory, 0, false, 20),
            make_entry(".secret", FileKind::File, 5, true, 30),
            make_entry("Beta.rs", FileKind::File, 250, false, 5),
        ];

        let idx = compute_visible_indices(&entries, &SortSpec::default(), &FilterSpec::default());
        let names: Vec<&str> = idx.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "Beta.rs", "zebra.txt"]);

        let idx_hidden = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Size,
                direction: SortDirection::Descending,
                directories_first: true,
            },
            &FilterSpec {
                show_hidden: true,
                query: String::new(),
            },
        );
        let names_hidden: Vec<&str> = idx_hidden.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(names_hidden, vec!["alpha", "Beta.rs", "zebra.txt", ".secret"]);

        let idx_filtered = compute_visible_indices(
            &entries,
            &SortSpec::default(),
            &FilterSpec {
                show_hidden: true,
                query: "sec".into(),
            },
        );
        assert_eq!(idx_filtered.len(), 1);
        assert_eq!(entries[idx_filtered[0]].name, ".secret");
    }
}
