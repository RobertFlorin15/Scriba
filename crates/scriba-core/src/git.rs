use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::{BoxFuture, VfsError};

/// Git status classification for a file or propagated directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitFileState {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflicted,
}

impl GitFileState {
    /// Short single-letter badge shown in file lists, grid tiles, and the Git panel.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Ignored => "!",
            Self::Conflicted => "U",
        }
    }

    /// Priority used when propagating child statuses upward onto parent directories.
    pub fn priority(self) -> u8 {
        match self {
            Self::Conflicted => 6,
            Self::Deleted => 5,
            Self::Modified => 4,
            Self::Renamed => 3,
            Self::Added => 2,
            Self::Untracked => 1,
            Self::Ignored => 0,
        }
    }
}

/// One changed path in a repository working tree and/or index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFileChange {
    pub repo_rel_path: String,
    pub abs_path: PathBuf,
    pub staged: Option<GitFileState>,
    pub unstaged: Option<GitFileState>,
}

/// Compact commit entry rendered inside the virtualized Git History tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommitSummary {
    pub full_sha: String,
    pub short_sha: String,
    pub subject: String,
    pub author_name: String,
    pub author_email: String,
    pub relative_time: String,
}

/// Classification for a single line inside a unified diff view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitDiffLineKind {
    FileHeader,
    HunkHeader,
    Added,
    Removed,
    Context,
}

/// One rendered line of a unified diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDiffLine {
    pub kind: GitDiffLineKind,
    pub text: String,
}

/// Parsed diff output displayed inside the Git Panel viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitDiffView {
    pub title: String,
    pub lines: Vec<GitDiffLine>,
    pub truncated: bool,
}

/// Local or remote branch entry listed inside the Git branch switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
}

/// Complete Git status snapshot for a local repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepoSnapshot {
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<GitFileChange>,
    pub ignored_paths: HashSet<PathBuf>,
    pub status_by_path: HashMap<PathBuf, GitFileState>,
    pub dirty_dirs: HashMap<PathBuf, GitFileState>,
}

impl GitRepoSnapshot {
    /// Returns the effective Git status for `path` (file or directory) within this repo.
    pub fn entry_status(&self, path: &Path, is_dir: bool) -> Option<GitFileState> {
        if !path.starts_with(&self.repo_root) {
            return None;
        }
        // Check ignored status on the path itself or any ancestor up to repo_root.
        let mut cursor = Some(path);
        while let Some(cur) = cursor {
            if cur == self.repo_root {
                break;
            }
            if self.ignored_paths.contains(cur) {
                return Some(GitFileState::Ignored);
            }
            cursor = cur.parent();
        }
        if is_dir {
            self.dirty_dirs.get(path).copied()
        } else {
            self.status_by_path.get(path).copied()
        }
    }

    pub fn staged_count(&self) -> usize {
        self.changes.iter().filter(|c| c.staged.is_some()).count()
    }

    pub fn unstaged_count(&self) -> usize {
        self.changes.iter().filter(|c| c.unstaged.is_some()).count()
    }

    pub fn total_dirty(&self) -> usize {
        self.changes.len()
    }
}

/// Async Git inspection and working-tree operations trait consumed by `scriba-ui`.
pub trait GitProvider: Send + Sync {
    fn inspect_dir(&self, dir: &Path) -> BoxFuture<'_, Option<GitRepoSnapshot>>;
    fn history(
        &self,
        repo_root: &Path,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<GitCommitSummary>, VfsError>>;
    fn working_diff(
        &self,
        repo_root: &Path,
        rel_path: &str,
        staged: bool,
        untracked: bool,
    ) -> BoxFuture<'_, Result<GitDiffView, VfsError>>;
    fn commit_diff(
        &self,
        repo_root: &Path,
        sha: &str,
    ) -> BoxFuture<'_, Result<GitDiffView, VfsError>>;
    fn stage(&self, repo_root: &Path, rel_paths: &[String]) -> BoxFuture<'_, Result<(), VfsError>>;
    fn stage_all(&self, repo_root: &Path) -> BoxFuture<'_, Result<(), VfsError>>;
    fn unstage(
        &self,
        repo_root: &Path,
        rel_paths: &[String],
    ) -> BoxFuture<'_, Result<(), VfsError>>;
    fn unstage_all(&self, repo_root: &Path) -> BoxFuture<'_, Result<(), VfsError>>;
    fn commit(&self, repo_root: &Path, message: &str) -> BoxFuture<'_, Result<String, VfsError>>;
    fn pull(&self, repo_root: &Path) -> BoxFuture<'_, Result<String, VfsError>>;
    fn push(&self, repo_root: &Path) -> BoxFuture<'_, Result<String, VfsError>>;
    fn list_branches(&self, repo_root: &Path) -> BoxFuture<'_, Result<Vec<GitBranchInfo>, VfsError>>;
    fn checkout_branch(
        &self,
        repo_root: &Path,
        branch: &str,
    ) -> BoxFuture<'_, Result<String, VfsError>>;
    fn create_branch(
        &self,
        repo_root: &Path,
        name: &str,
    ) -> BoxFuture<'_, Result<String, VfsError>>;
    fn clone_repo(
        &self,
        clone_url: &str,
        dest_dir: &Path,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>>;
    fn clone_repo_partial(
        &self,
        clone_url: &str,
        dest_dir: &Path,
        subpath: &str,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>>;
}
