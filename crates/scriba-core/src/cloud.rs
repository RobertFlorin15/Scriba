use std::path::PathBuf;

use crate::{BoxFuture, ScribaUri, VfsError};

/// Supported cloud account integrations in Scriba.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudProviderId {
    GitHub,
    GoogleDrive,
}

/// Authentication state for a cloud provider integration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CloudAccountStatus {
    #[default]
    SignedOut,
    SignedIn {
        username: String,
        display_name: Option<String>,
        avatar_url: Option<String>,
    },
}

impl CloudAccountStatus {
    pub fn is_signed_in(&self) -> bool {
        matches!(self, Self::SignedIn { .. })
    }

    pub fn username(&self) -> Option<&str> {
        match self {
            Self::SignedIn { username, .. } => Some(username.as_str()),
            Self::SignedOut => None,
        }
    }
}

/// Compact metadata for a GitHub repository displayed in `github://` views and clone dialogs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubRepoSummary {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub default_branch: String,
    pub clone_url: String,
    pub html_url: String,
    pub is_private: bool,
    pub stars: u32,
    pub language: Option<String>,
}

/// Async GitHub authentication, metadata, and file materialization contract consumed by `scriba-ui`.
pub trait GitHubService: Send + Sync {
    fn status(&self) -> CloudAccountStatus;
    fn restore_session(&self) -> BoxFuture<'_, CloudAccountStatus>;
    fn has_gh_cli_session(&self) -> BoxFuture<'_, bool>;
    fn sign_in_with_gh_cli(&self) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>>;
    fn sign_in_with_token(&self, token: &str) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>>;
    fn sign_out(&self) -> BoxFuture<'_, Result<(), VfsError>>;
    fn repo_summary(&self, uri: &ScribaUri) -> BoxFuture<'_, Option<GitHubRepoSummary>>;
    fn materialize_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<PathBuf, VfsError>>;
    fn materialize_for_copy(
        &self,
        uri: &ScribaUri,
        is_dir: bool,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>>;
    fn fetch_avatar(&self) -> BoxFuture<'_, Option<PathBuf>>;
    fn web_url(&self, uri: &ScribaUri) -> String;
    /// Returns the decoded relative subfolder path when `uri` points inside a repository
    /// (e.g. `github://owner/repo/crates/scriba-ui` -> `Some("crates/scriba-ui")`),
    /// or `None` at the repo root, owner view, or GitHub root.
    fn repo_subpath(&self, uri: &ScribaUri) -> Option<String>;
}
