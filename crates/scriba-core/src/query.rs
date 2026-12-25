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

fn is_word_sep(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | '/' | '(' | '[')
}

fn find_word_boundary(haystack: &str, needle: &str) -> Option<usize> {
    haystack.match_indices(needle).find_map(|(idx, _)| {
        if idx == 0 {
            Some(0)
        } else if haystack[..idx].chars().next_back().is_some_and(is_word_sep) {
            Some(idx)
        } else {
            None
        }
    })
}

/// Scores a file or folder name against a lowercased query and its whitespace-separated tokens.
///
/// Lower tiers sort first:
/// - `0`: exact name or exact stem match
/// - `1`: prefix match
/// - `2`: word-boundary match (all tokens start at a word boundary)
/// - `3`: mid-word substring match
pub fn search_match_rank(name: &str, query_lower: &str, tokens: &[&str]) -> Option<(u8, usize)> {
    let name_lower = name.to_lowercase();
    if tokens.len() == 1 {
        let q = tokens[0];
        let stem = name_lower
            .rsplit_once('.')
            .map(|(s, _)| s)
            .filter(|s| !s.is_empty())
            .unwrap_or(&name_lower);
        if name_lower == q || stem == q {
            return Some((0, 0));
        }
        if name_lower.starts_with(q) {
            return Some((1, 0));
        }
        if let Some(idx) = find_word_boundary(&name_lower, q) {
            return Some((2, idx));
        }
        return name_lower.find(q).map(|idx| (3, idx));
    }

    if !tokens.iter().all(|t| name_lower.contains(t)) {
        return None;
    }
    if name_lower == query_lower {
        return Some((0, 0));
    }
    if name_lower.starts_with(query_lower) {
        return Some((1, 0));
    }
    if let Some(idx) = find_word_boundary(&name_lower, query_lower) {
        return Some((2, idx));
    }
    if tokens
        .iter()
        .all(|t| find_word_boundary(&name_lower, t).is_some())
    {
        if name_lower.starts_with(tokens[0]) {
            return Some((2, 0));
        }
        let first_pos = find_word_boundary(&name_lower, tokens[0]).unwrap_or(0);
        return Some((2, first_pos));
    }
    let first_pos = name_lower.find(tokens[0]).unwrap_or(0);
    Some((3, first_pos))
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
    let query_lower = filter.query.trim().to_lowercase();
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    let has_query = !tokens.is_empty();
    let show_hidden = filter.show_hidden || query_lower.starts_with('.');

    let compare_entries = |a_ix: usize, b_ix: usize| -> Ordering {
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
    };

    if !has_query {
        let mut indices: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.is_hidden)
            .map(|(ix, _)| ix)
            .collect();
        indices.sort_unstable_by(|&a_ix, &b_ix| compare_entries(a_ix, b_ix));
        return indices;
    }

    let mut ranked: Vec<(usize, (u8, usize))> = entries
        .iter()
        .enumerate()
        .filter_map(|(ix, entry)| {
            if !show_hidden && entry.is_hidden {
                return None;
            }
            let rank = search_match_rank(&entry.name, &query_lower, &tokens)?;
            Some((ix, rank))
        })
        .collect();

    ranked.sort_unstable_by(|&(a_ix, a_rank), &(b_ix, b_rank)| {
        a_rank
            .cmp(&b_rank)
            .then_with(|| compare_entries(a_ix, b_ix))
    });

    ranked.into_iter().map(|(ix, _)| ix).collect()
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

/// Combines matches from the current directory (`local_entries`) with streamed
/// subfolder matches (`recursive_entries`).
///
/// Current-folder matches always appear first (using `compute_visible_indices`),
/// followed by subfolder matches ordered by match tier, shallowest depth,
/// match position, optional directories-first, and case-insensitive name.
/// Indices `< local_entries.len()` refer to `local_entries`; indices
/// `>= local_entries.len()` refer to `recursive_entries[ix - local_entries.len()]`.
pub fn compute_search_indices(
    local_entries: &[VfsEntry],
    recursive_entries: &[VfsEntry],
    root_uri: &ScribaUri,
    sort: &SortSpec,
    filter: &FilterSpec,
) -> Vec<usize> {
    let mut out = compute_visible_indices(local_entries, sort, filter);
    let query_lower = filter.query.trim().to_lowercase();
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.is_empty() || recursive_entries.is_empty() {
        return out;
    }

    let show_hidden = filter.show_hidden || query_lower.starts_with('.');
    let root_prefix = root_uri.as_str().trim_end_matches('/');
    let mut ranked: Vec<(usize, (u8, usize), usize)> = recursive_entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            if !show_hidden && entry.is_hidden {
                return None;
            }
            let rank = search_match_rank(&entry.name, &query_lower, &tokens)?;
            let depth = relative_depth(&entry.uri, root_prefix);
            Some((i, rank, depth))
        })
        .collect();

    ranked.sort_by(|&(ia, ra, da), &(ib, rb, db)| {
        ra.0.cmp(&rb.0)
            .then_with(|| da.cmp(&db))
            .then_with(|| ra.1.cmp(&rb.1))
            .then_with(|| {
                if sort.directories_first {
                    let a_dir = recursive_entries[ia].is_dir_like();
                    let b_dir = recursive_entries[ib].is_dir_like();
                    if a_dir != b_dir {
                        return if a_dir {
                            Ordering::Less
                        } else {
                            Ordering::Greater
                        };
                    }
                }
                Ordering::Equal
            })
            .then_with(|| compare_ascii_ci(&recursive_entries[ia].name, &recursive_entries[ib].name))
    });

    let offset = local_entries.len();
    out.extend(ranked.into_iter().map(|(i, _, _)| offset + i));
    out
}

fn relative_depth(entry_uri: &ScribaUri, root_prefix: &str) -> usize {
    let raw = entry_uri.as_str();
    let rel = raw
        .strip_prefix(root_prefix)
        .unwrap_or(raw)
        .trim_start_matches('/');
    rel.matches('/').count()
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

    #[test]
    fn ranks_search_results_like_nautilus() {
        let entries = vec![
            make_entry("repro.txt", FileKind::File, 10, false, 1),
            make_entry("Default Project", FileKind::Directory, 0, false, 2),
            make_entry("MatLab - projects", FileKind::Directory, 0, false, 3),
            make_entry("proiectpula.zip", FileKind::File, 20, false, 4),
            make_entry("prompt_spalatorie.md", FileKind::File, 30, false, 5),
            make_entry("Programare", FileKind::Directory, 0, false, 6),
            make_entry("proiectpula", FileKind::Directory, 0, false, 7),
            make_entry("pro", FileKind::Directory, 0, false, 8),
            make_entry(".gitignore", FileKind::File, 5, true, 9),
        ];

        let idx = compute_visible_indices(
            &entries,
            &SortSpec::default(),
            &FilterSpec {
                show_hidden: false,
                query: "pro".into(),
            },
        );
        let names: Vec<&str> = idx.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "pro",
                "Programare",
                "proiectpula",
                "proiectpula.zip",
                "prompt_spalatorie.md",
                "Default Project",
                "MatLab - projects",
                "repro.txt",
            ]
        );

        let multi = compute_visible_indices(
            &entries,
            &SortSpec::default(),
            &FilterSpec {
                show_hidden: false,
                query: "mat pro".into(),
            },
        );
        let multi_names: Vec<&str> = multi.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(multi_names, vec!["MatLab - projects"]);

        let hidden = compute_visible_indices(
            &entries,
            &SortSpec::default(),
            &FilterSpec {
                show_hidden: false,
                query: ".git".into(),
            },
        );
        let hidden_names: Vec<&str> = hidden.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(hidden_names, vec![".gitignore"]);
    }

    #[test]
    fn ranks_current_folder_matches_before_recursive_subfolder_matches() {
        let root = ScribaUri::parse("file:///home/user").unwrap();
        let make_at = |uri: &str, name: &str, kind: FileKind| VfsEntry {
            uri: ScribaUri::parse(uri).unwrap(),
            name: name.to_string(),
            display_name: None,
            kind,
            size: 10,
            modified: None,
            accessed: None,
            created: None,
            mime_type: None,
            icon_name: None,
            is_hidden: name.starts_with('.'),
            is_readable: true,
            is_writable: true,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        };

        let local = vec![
            make_at("file:///home/user/Default%20Project", "Default Project", FileKind::Directory),
            make_at("file:///home/user/notes.txt", "notes.txt", FileKind::File),
        ];
        let recursive = vec![
            make_at("file:///home/user/Downloads/pro.pdf", "pro.pdf", FileKind::File),
            make_at("file:///home/user/Downloads/provocare.pdf", "provocare.pdf", FileKind::File),
            make_at("file:///home/user/a/b/c/interprocess", "interprocess", FileKind::Directory),
            make_at("file:///home/user/Documents/provocare2.pdf", "provocare2.pdf", FileKind::File),
            make_at("file:///home/user/Documents/deep/pro_sub.txt", "pro_sub.txt", FileKind::File),
        ];

        let idx = compute_search_indices(
            &local,
            &recursive,
            &root,
            &SortSpec::default(),
            &FilterSpec {
                show_hidden: false,
                query: "pro".into(),
            },
        );
        let names: Vec<&str> = idx
            .iter()
            .map(|&i| {
                if i < local.len() {
                    local[i].name.as_str()
                } else {
                    recursive[i - local.len()].name.as_str()
                }
            })
            .collect();

        assert_eq!(
            names,
            vec![
                "Default Project",
                "pro.pdf",
                "provocare.pdf",
                "provocare2.pdf",
                "pro_sub.txt",
                "interprocess",
            ]
        );
    }
}
