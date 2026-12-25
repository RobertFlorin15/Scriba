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

/// Google Drive storage quota reported by Drive API v3 `/about`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriveStorageQuota {
    pub usage_bytes: u64,
    pub limit_bytes: Option<u64>,
}

/// Async Google Drive authentication, metadata, materialization, and upload contract
/// consumed by `scriba-ui`.
pub trait GoogleDriveService: Send + Sync {
    fn status(&self) -> CloudAccountStatus;
    fn restore_session(&self) -> BoxFuture<'_, CloudAccountStatus>;
    fn has_goa_account(&self) -> BoxFuture<'_, Option<String>>;
    fn saved_client_credentials(&self) -> (String, String);
    fn sign_in_with_goa(&self) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>>;
    fn start_oauth_pkce_sign_in(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>>;
    fn cancel_oauth_sign_in(&self);
    fn sign_in_with_access_token(
        &self,
        access_token: &str,
    ) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>>;
    fn sign_out(&self) -> BoxFuture<'_, Result<(), VfsError>>;
    fn storage_quota(&self) -> BoxFuture<'_, Option<DriveStorageQuota>>;
    /// Returns `Ok(Some(local_path))` for downloadable files, or `Ok(None)` for native
    /// Google Docs/Sheets/Slides items that should open in the browser via `web_url`.
    fn materialize_for_open(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<Option<PathBuf>, VfsError>>;
    fn materialize_for_copy(
        &self,
        uri: &ScribaUri,
        is_dir: bool,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>>;
    fn upload_local_paths(
        &self,
        sources: &[PathBuf],
        dest_dir_uri: &ScribaUri,
    ) -> BoxFuture<'_, Result<usize, VfsError>>;
    fn trash_items(&self, uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), VfsError>>;
    fn web_url(&self, uri: &ScribaUri) -> String;
}
