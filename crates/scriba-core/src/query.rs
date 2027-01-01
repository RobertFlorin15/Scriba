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
            field: SortField::Modified,
            direction: SortDirection::Descending,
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
    if tokens.is_empty() {
        return None;
    }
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
    let norm_q = tokens.join(" ");
    if name_lower == query_lower || name_lower == norm_q {
        return Some((0, 0));
    }
    if name_lower.starts_with(query_lower) || name_lower.starts_with(&norm_q) {
        return Some((1, 0));
    }
    if let Some(idx) = find_word_boundary(&name_lower, &norm_q)
        .or_else(|| find_word_boundary(&name_lower, query_lower))
    {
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
            SortField::Name => compare_natural_ci(&a.name, &b.name),
            SortField::Size => a.size.cmp(&b.size),
            SortField::Modified => a.modified.cmp(&b.modified),
            SortField::Kind => compare_entry_kind(a, b),
        };

        let ordered = match sort.direction {
            SortDirection::Ascending => primary,
            SortDirection::Descending => primary.reverse(),
        };

        ordered.then_with(|| compare_natural_ci(&a.name, &b.name))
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

/// Case-insensitive natural collation (e.g. `file2.txt` before `file10.txt`).
/// Maintains a strict weak ordering by deferring leading-zero/case tie-breaks
/// until the very end of the comparison.
fn compare_natural_ci(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ia = 0;
    let mut ib = 0;

    while ia < ab.len() && ib < bb.len() {
        let ac = ab[ia];
        let bc = bb[ib];
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let ea = ia + ab[ia..].iter().take_while(|c| c.is_ascii_digit()).count();
            let eb = ib + bb[ib..].iter().take_while(|c| c.is_ascii_digit()).count();
            let ta = &ab[ia..ea];
            let tb = &bb[ib..eb];
            let za = ta.iter().position(|&c| c != b'0').unwrap_or(ta.len());
            let zb = tb.iter().position(|&c| c != b'0').unwrap_or(tb.len());
            let na = &ta[za..];
            let nb = &tb[zb..];
            match na.len().cmp(&nb.len()).then_with(|| na.cmp(nb)) {
                Ordering::Equal => {
                    ia = ea;
                    ib = eb;
                }
                other => return other,
            }
        } else {
            match ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase()) {
                Ordering::Equal => {
                    ia += 1;
                    ib += 1;
                }
                other => return other,
            }
        }
    }

    (ab.len() - ia)
        .cmp(&(bb.len() - ib))
        .then_with(|| a.cmp(b))
}

fn entry_kind_rank(entry: &VfsEntry) -> u8 {
    if entry.is_dir_like() {
        0
    } else if matches!(entry.kind, crate::FileKind::File) {
        1
    } else if matches!(entry.kind, crate::FileKind::Symlink { .. }) {
        2
    } else {
        3
    }
}

fn compare_entry_kind(a: &VfsEntry, b: &VfsEntry) -> Ordering {
    let ra = entry_kind_rank(a);
    let rb = entry_kind_rank(b);
    ra.cmp(&rb).then_with(|| {
        let key_a = a.extension().or(a.mime_type.as_deref()).unwrap_or("");
        let key_b = b.extension().or(b.mime_type.as_deref()).unwrap_or("");
        let by_key = compare_ascii_ci(key_a, key_b);
        if ra == 3 {
            by_key.then_with(|| a.kind.short_label().cmp(b.kind.short_label()))
        } else {
            by_key
        }
    })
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
            .then_with(|| {
                compare_natural_ci(&recursive_entries[ia].name, &recursive_entries[ib].name)
            })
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
        assert_eq!(names, vec!["alpha", "zebra.txt", "Beta.rs"]);

        let idx_name = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Name,
                direction: SortDirection::Ascending,
                directories_first: true,
            },
            &FilterSpec::default(),
        );
        let names_alpha: Vec<&str> = idx_name.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(names_alpha, vec!["alpha", "Beta.rs", "zebra.txt"]);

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
            make_entry("Sample - projects", FileKind::Directory, 0, false, 3),
            make_entry("project_notes.zip", FileKind::File, 20, false, 4),
            make_entry("prompt_draft.md", FileKind::File, 30, false, 5),
            make_entry("Profiles", FileKind::Directory, 0, false, 6),
            make_entry("Projects", FileKind::Directory, 0, false, 7),
            make_entry("pro", FileKind::Directory, 0, false, 8),
            make_entry(".gitignore", FileKind::File, 5, true, 9),
        ];

        let name_sort = SortSpec {
            field: SortField::Name,
            direction: SortDirection::Ascending,
            directories_first: true,
        };

        let idx = compute_visible_indices(
            &entries,
            &name_sort,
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
                "Profiles",
                "Projects",
                "project_notes.zip",
                "prompt_draft.md",
                "Default Project",
                "Sample - projects",
                "repro.txt",
            ]
        );

        let multi = compute_visible_indices(
            &entries,
            &name_sort,
            &FilterSpec {
                show_hidden: false,
                query: "sam pro".into(),
            },
        );
        let multi_names: Vec<&str> = multi.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(multi_names, vec!["Sample - projects"]);

        let hidden = compute_visible_indices(
            &entries,
            &name_sort,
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
            make_at("file:///home/user/Downloads/proposal.pdf", "proposal.pdf", FileKind::File),
            make_at("file:///home/user/a/b/c/interprocess", "interprocess", FileKind::Directory),
            make_at("file:///home/user/Documents/proposal2.pdf", "proposal2.pdf", FileKind::File),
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
                "proposal.pdf",
                "proposal2.pdf",
                "pro_sub.txt",
                "interprocess",
            ]
        );
    }

    #[test]
    fn default_sort_is_last_modified_dirs_first() {
        let def = SortSpec::default();
        assert_eq!(def.field, SortField::Modified);
        assert_eq!(def.direction, SortDirection::Descending);
        assert!(def.directories_first);
    }

    #[test]
    fn sort_name_natural_and_reverse() {
        let entries = vec![
            make_entry("file10.txt", FileKind::File, 10, false, 1),
            make_entry("file2.txt", FileKind::File, 10, false, 2),
            make_entry("file01.txt", FileKind::File, 10, false, 3),
            make_entry("file1.txt", FileKind::File, 10, false, 4),
            make_entry("alpha.txt", FileKind::File, 10, false, 5),
        ];

        let asc = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Name,
                direction: SortDirection::Ascending,
                directories_first: true,
            },
            &FilterSpec::default(),
        );
        let asc_names: Vec<&str> = asc.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(
            asc_names,
            vec!["alpha.txt", "file01.txt", "file1.txt", "file2.txt", "file10.txt"]
        );

        let desc = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Name,
                direction: SortDirection::Descending,
                directories_first: true,
            },
            &FilterSpec::default(),
        );
        let desc_names: Vec<&str> = desc.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(
            desc_names,
            vec!["file10.txt", "file2.txt", "file1.txt", "file01.txt", "alpha.txt"]
        );
    }

    #[test]
    fn sort_first_and_last_modified_with_none() {
        let mut no_time = make_entry("no_time.txt", FileKind::File, 10, false, 0);
        no_time.modified = None;
        let entries = vec![
            make_entry("mid.txt", FileKind::File, 10, false, 100),
            no_time,
            make_entry("new.txt", FileKind::File, 10, false, 300),
            make_entry("old.txt", FileKind::File, 10, false, 20),
        ];

        let last_mod = compute_visible_indices(&entries, &SortSpec::default(), &FilterSpec::default());
        let last_names: Vec<&str> = last_mod.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(last_names, vec!["new.txt", "mid.txt", "old.txt", "no_time.txt"]);

        let first_mod = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Modified,
                direction: SortDirection::Ascending,
                directories_first: true,
            },
            &FilterSpec::default(),
        );
        let first_names: Vec<&str> = first_mod.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(first_names, vec!["no_time.txt", "old.txt", "mid.txt", "new.txt"]);
    }

    #[test]
    fn sort_by_type_groups_extensions_and_mimes() {
        let mut doc = make_entry("readme", FileKind::File, 10, false, 1);
        doc.mime_type = Some("text/plain".into());
        let mut bin = make_entry("runner", FileKind::File, 10, false, 1);
        bin.mime_type = Some("application/x-executable".into());

        let entries = vec![
            make_entry("z.zip", FileKind::File, 10, false, 1),
            make_entry("b.md", FileKind::File, 10, false, 1),
            make_entry("a.md", FileKind::File, 10, false, 1),
            doc,
            bin,
            make_entry("folder", FileKind::Directory, 0, false, 1),
        ];

        let idx = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Kind,
                direction: SortDirection::Ascending,
                directories_first: true,
            },
            &FilterSpec::default(),
        );
        let names: Vec<&str> = idx.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(
            names,
            vec!["folder", "runner", "a.md", "b.md", "readme", "z.zip"]
        );
    }

    #[test]
    fn sort_directories_first_false_mixes_entries() {
        let entries = vec![
            make_entry("older_dir", FileKind::Directory, 0, false, 10),
            make_entry("newest.txt", FileKind::File, 10, false, 500),
            make_entry("mid_dir", FileKind::Directory, 0, false, 200),
            make_entry("oldest.txt", FileKind::File, 10, false, 1),
        ];

        let idx = compute_visible_indices(
            &entries,
            &SortSpec {
                field: SortField::Modified,
                direction: SortDirection::Descending,
                directories_first: false,
            },
            &FilterSpec::default(),
        );
        let names: Vec<&str> = idx.iter().map(|&i| entries[i].name.as_str()).collect();
        assert_eq!(
            names,
            vec!["newest.txt", "mid_dir", "older_dir", "oldest.txt"]
        );
    }

    #[test]
    fn search_match_rank_handles_empty_tokens_and_extra_spaces() {
        assert_eq!(search_match_rank("alpha.txt", "", &[]), None);
        assert_eq!(
            search_match_rank("my doc", "my   doc", &["my", "doc"]),
            Some((0, 0))
        );
        assert_eq!(
            search_match_rank("my doc.pdf", "my   doc", &["my", "doc"]),
            Some((1, 0))
        );
    }
}
