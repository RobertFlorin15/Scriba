use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use chrono::DateTime;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use scriba_core::{
    BoxFuture, CloudAccountStatus, DirStream, FileKind, GitHubRepoSummary, GitHubService,
    ScribaUri, VfsEntry, VfsError, VfsProvider, WatchStream,
};
use serde::Deserialize;

use crate::secrets::KeyringStore;

const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_USER_AGENT: &str = concat!("Scriba/", env!("CARGO_PKG_VERSION"));
const KEYRING_SERVICE: &str = "github";
const KEYRING_ACCOUNT: &str = "token";
const AVATAR_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const MAX_COPY_FILES: usize = 120;
const MAX_COPY_BYTES: u64 = 25 * 1024 * 1024;
const MAX_REPO_PAGES: usize = 5;

const SEG_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

#[derive(Clone, Debug, PartialEq, Eq)]
enum GitHubPath {
    Root,
    Owner {
        owner: String,
    },
    RepoContent {
        owner: String,
        repo: String,
        path: String,
    },
}

fn parse_github_uri(uri: &ScribaUri) -> Result<GitHubPath, VfsError> {
    if uri.scheme() != "github" {
        return Err(VfsError::UnsupportedScheme(uri.scheme().to_string()));
    }
    let rest = uri
        .as_str()
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or("");
    let segs: Vec<String> = rest
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    match segs.as_slice() {
        [] => Ok(GitHubPath::Root),
        [owner] => Ok(GitHubPath::Owner {
            owner: owner.clone(),
        }),
        [owner, repo, tail @ ..] => Ok(GitHubPath::RepoContent {
            owner: owner.clone(),
            repo: repo.clone(),
            path: tail.join("/"),
        }),
    }
}

fn encode_api_path(rel_path: &str) -> String {
    rel_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| utf8_percent_encode(s, SEG_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn github_uri(owner: &str, repo: Option<&str>, rel_path: Option<&str>) -> ScribaUri {
    let mut raw = format!("github://{}", utf8_percent_encode(owner, SEG_ENCODE_SET));
    if let Some(r) = repo {
        raw.push('/');
        raw.push_str(&utf8_percent_encode(r, SEG_ENCODE_SET).to_string());
    }
    if let Some(p) = rel_path
        && !p.is_empty()
    {
        raw.push('/');
        raw.push_str(&encode_api_path(p));
    }
    ScribaUri::parse(&raw).unwrap_or_else(|_| ScribaUri::parse("github:///").expect("valid uri"))
}

fn build_web_url(uri: &ScribaUri) -> String {
    match parse_github_uri(uri) {
        Ok(GitHubPath::Root) => "https://github.com".into(),
        Ok(GitHubPath::Owner { owner }) => {
            format!("https://github.com/{}", utf8_percent_encode(&owner, SEG_ENCODE_SET))
        }
        Ok(GitHubPath::RepoContent { owner, repo, path }) if path.is_empty() => {
            format!(
                "https://github.com/{}/{}",
                utf8_percent_encode(&owner, SEG_ENCODE_SET),
                utf8_percent_encode(&repo, SEG_ENCODE_SET)
            )
        }
        Ok(GitHubPath::RepoContent { owner, repo, path }) => {
            format!(
                "https://github.com/{}/{}/blob/HEAD/{}",
                utf8_percent_encode(&owner, SEG_ENCODE_SET),
                utf8_percent_encode(&repo, SEG_ENCODE_SET),
                encode_api_path(&path)
            )
        }
        Err(_) => "https://github.com".into(),
    }
}

fn parse_rfc3339(raw: Option<&str>) -> Option<SystemTime> {
    let dt = DateTime::parse_from_rfc3339(raw?).ok()?;
    Some(SystemTime::from(dt))
}

#[derive(Deserialize)]
struct ApiUser {
    login: String,
    name: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct ApiOwner {
    login: String,
}

#[derive(Deserialize)]
struct ApiRepo {
    name: String,
    full_name: String,
    owner: ApiOwner,
    description: Option<String>,
    #[serde(default = "default_branch")]
    default_branch: String,
    clone_url: String,
    html_url: String,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    stargazers_count: u32,
    language: Option<String>,
    #[serde(default)]
    size: u64,
    pushed_at: Option<String>,
}

fn default_branch() -> String {
    "main".into()
}

impl ApiRepo {
    fn into_summary(self) -> (GitHubRepoSummary, u64, Option<SystemTime>) {
        let modified = parse_rfc3339(self.pushed_at.as_deref());
        let bytes = self.size.saturating_mul(1024);
        let summary = GitHubRepoSummary {
            owner: self.owner.login,
            name: self.name,
            full_name: self.full_name,
            description: self.description,
            default_branch: self.default_branch,
            clone_url: self.clone_url,
            html_url: self.html_url,
            is_private: self.private,
            stars: self.stargazers_count,
            language: self.language,
        };
        (summary, bytes, modified)
    }
}

#[derive(Deserialize)]
struct ApiContentItem {
    name: String,
    path: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    target: Option<String>,
}

fn repo_to_entry(
    summary: &GitHubRepoSummary,
    size_bytes: u64,
    modified: Option<SystemTime>,
    current_user: Option<&str>,
) -> VfsEntry {
    let display = if current_user.is_some_and(|u| u.eq_ignore_ascii_case(&summary.owner)) {
        summary.name.clone()
    } else {
        summary.full_name.clone()
    };
    VfsEntry {
        uri: github_uri(&summary.owner, Some(&summary.name), None),
        name: display,
        display_name: None,
        kind: FileKind::Directory,
        size: size_bytes,
        modified,
        accessed: None,
        created: None,
        mime_type: Some("inode/directory".into()),
        icon_name: None,
        is_hidden: false,
        is_readable: true,
        is_writable: false,
        unix_mode: None,
        symlink_target: None,
        trash_orig_path: None,
        trash_deleted_at: None,
    }
}

fn content_to_entry(owner: &str, repo: &str, item: ApiContentItem) -> VfsEntry {
    let kind = match item.kind.as_str() {
        "dir" => FileKind::Directory,
        "symlink" => FileKind::Symlink {
            target_is_dir: false,
            broken: false,
        },
        "submodule" => FileKind::MountPoint,
        _ => FileKind::File,
    };
    let is_dir = kind.is_dir_like();
    let is_hidden = item.name.starts_with('.');
    VfsEntry {
        uri: github_uri(owner, Some(repo), Some(&item.path)),
        name: item.name,
        display_name: None,
        kind,
        size: if is_dir { 0 } else { item.size },
        modified: None,
        accessed: None,
        created: None,
        mime_type: if is_dir {
            Some("inode/directory".into())
        } else {
            None
        },
        icon_name: None,
        is_hidden,
        is_readable: true,
        is_writable: false,
        unix_mode: None,
        symlink_target: item.target,
        trash_orig_path: None,
        trash_deleted_at: None,
    }
}

fn parse_repos_json(
    raw: &str,
    current_user: Option<&str>,
) -> Result<Vec<(GitHubRepoSummary, VfsEntry)>, VfsError> {
    let api_repos: Vec<ApiRepo> = serde_json::from_str(raw)
        .map_err(|e| VfsError::Other(format!("failed to parse GitHub repos response: {e}")))?;
    Ok(api_repos
        .into_iter()
        .map(|r| {
            let (summary, bytes, modified) = r.into_summary();
            let entry = repo_to_entry(&summary, bytes, modified, current_user);
            (summary, entry)
        })
        .collect())
}

fn parse_contents_json(owner: &str, repo: &str, raw: &str) -> Result<Vec<VfsEntry>, VfsError> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('[') {
        let items: Vec<ApiContentItem> = serde_json::from_str(raw)
            .map_err(|e| VfsError::Other(format!("failed to parse GitHub directory: {e}")))?;
        Ok(items
            .into_iter()
            .map(|item| content_to_entry(owner, repo, item))
            .collect())
    } else if trimmed.starts_with('{') {
        Err(VfsError::InvalidUri("not a directory".into()))
    } else {
        Err(VfsError::Other(
            "unexpected GitHub contents response".into(),
        ))
    }
}

fn parse_stat_json(
    uri: &ScribaUri,
    owner: &str,
    repo: &str,
    path: &str,
    raw: &str,
) -> Result<VfsEntry, VfsError> {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('[') {
        let name = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(repo)
            .to_string();
        let is_hidden = name.starts_with('.');
        Ok(VfsEntry {
            uri: uri.clone(),
            name,
            display_name: None,
            kind: FileKind::Directory,
            size: 0,
            modified: None,
            accessed: None,
            created: None,
            mime_type: Some("inode/directory".into()),
            icon_name: None,
            is_hidden,
            is_readable: true,
            is_writable: false,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        })
    } else if trimmed.starts_with('{') {
        let single: ApiContentItem = serde_json::from_str(raw)
            .map_err(|e| VfsError::Other(format!("failed to parse GitHub entry: {e}")))?;
        Ok(content_to_entry(owner, repo, single))
    } else {
        Err(VfsError::Other("unexpected GitHub stat response".into()))
    }
}

fn parse_next_link_header(link_header: &str) -> Option<String> {
    for part in link_header.split(',') {
        let mut sections = part.split(';');
        let url_part = sections.next()?.trim();
        let is_next = sections.any(|param| {
            let p = param.trim();
            p.eq_ignore_ascii_case("rel=\"next\"") || p.eq_ignore_ascii_case("rel=next")
        });
        if is_next
            && let Some(url) = url_part
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'))
            && !url.is_empty()
        {
            return Some(url.to_string());
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenValidationFailure {
    /// HTTP 401 — token is revoked or invalid and should be purged from keyring.
    InvalidCredentials,
    /// HTTP 403 rate limit or transient failure — keep stored token intact.
    KeepToken,
}

fn classify_token_status(status: u16, _rate_limited: bool) -> TokenValidationFailure {
    if status == 401 {
        TokenValidationFailure::InvalidCredentials
    } else {
        TokenValidationFailure::KeepToken
    }
}

struct ApiResponse {
    status: u16,
    body: String,
    rate_limited: bool,
    next_link: Option<String>,
}

fn sanitize_cache_path(root: &Path, owner: &str, repo: &str, rel_path: &str) -> Result<PathBuf, VfsError> {
    let mut out = root.to_path_buf();
    for seg in [owner, repo] {
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(name)), None) => out.push(name),
            _ => return Err(VfsError::InvalidUri(format!("unsafe GitHub path segment: {seg}"))),
        }
    }
    for seg in rel_path.split('/').filter(|s| !s.is_empty()) {
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(name)), None) => out.push(name),
            _ => return Err(VfsError::InvalidUri(format!("unsafe GitHub file segment: {seg}"))),
        }
    }
    Ok(out)
}

fn sanitize_avatar_stem(username: &str) -> String {
    let clean: String = username
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "user".into()
    } else {
        clean
    }
}

fn avatar_sized_url(base_url: &str) -> String {
    if base_url.contains('?') {
        format!("{base_url}&s=64")
    } else {
        format!("{base_url}?s=64")
    }
}

fn avatar_ext_from_content_type(ct: Option<&str>) -> &'static str {
    match ct.unwrap_or("").to_ascii_lowercase().as_str() {
        s if s.contains("jpeg") || s.contains("jpg") => "jpg",
        s if s.contains("webp") => "webp",
        _ => "png",
    }
}

fn default_cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("scriba").join("github")
}

struct GitHubState {
    token: Option<String>,
    status: CloudAccountStatus,
    repos_cache: HashMap<(String, String), GitHubRepoSummary>,
}

/// GitHub REST API v3 provider implementing both [`GitHubService`] and [`VfsProvider`]
/// for the `github://` virtual filesystem scheme.
pub struct GitHubProvider {
    agent: ureq::Agent,
    keyring: KeyringStore,
    cache_dir: PathBuf,
    state: Arc<RwLock<GitHubState>>,
}

impl Default for GitHubProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHubProvider {
    pub fn new() -> Self {
        let config = ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(25)))
            .http_status_as_error(false)
            .build();
        Self {
            agent: config.into(),
            keyring: KeyringStore::new(),
            cache_dir: default_cache_dir(),
            state: Arc::new(RwLock::new(GitHubState {
                token: None,
                status: CloudAccountStatus::SignedOut,
                repos_cache: HashMap::new(),
            })),
        }
    }

    fn current_token(&self) -> Option<String> {
        self.state.read().ok().and_then(|s| s.token.clone())
    }

    fn current_username(&self) -> Option<String> {
        self.state
            .read()
            .ok()
            .and_then(|s| s.status.username().map(ToOwned::to_owned))
    }

    fn api_get(&self, url: &str, token: Option<&str>, accept: &str) -> Result<ApiResponse, VfsError> {
        let mut req = self
            .agent
            .get(url)
            .header("User-Agent", GITHUB_USER_AGENT)
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tok) = token {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        let resp = req
            .call()
            .map_err(|e| VfsError::Io(format!("GitHub request failed: {e}")))?;
        let status = resp.status().as_u16();
        let rate_limited = status == 403
            && resp
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v == "0");
        let next_link = resp
            .headers()
            .get("link")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_next_link_header);
        let body = resp
            .into_body()
            .read_to_string()
            .map_err(|e| VfsError::Io(format!("failed reading GitHub response: {e}")))?;
        Ok(ApiResponse {
            status,
            body,
            rate_limited,
            next_link,
        })
    }

    fn api_get_bytes(&self, url: &str, token: Option<&str>, max_bytes: Option<usize>) -> Result<Vec<u8>, VfsError> {
        let mut req = self
            .agent
            .get(url)
            .header("User-Agent", GITHUB_USER_AGENT)
            .header("Accept", "application/vnd.github.raw+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tok) = token {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        let resp = req
            .call()
            .map_err(|e| VfsError::Io(format!("GitHub download failed: {e}")))?;
        let status = resp.status().as_u16();
        let rate_limited = status == 403
            && resp
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v == "0");
        if status >= 400 {
            let body = resp.into_body().read_to_string().unwrap_or_default();
            return Err(map_api_error(status, &body, rate_limited, url));
        }
        let mut buf = Vec::new();
        let mut reader = resp.into_body().into_reader();
        if let Some(limit) = max_bytes {
            reader
                .by_ref()
                .take(limit as u64)
                .read_to_end(&mut buf)
                .map_err(|e| VfsError::Io(format!("failed reading GitHub preview: {e}")))?;
        } else {
            reader
                .read_to_end(&mut buf)
                .map_err(|e| VfsError::Io(format!("failed reading GitHub file: {e}")))?;
        }
        Ok(buf)
    }

    fn validate_token_sync(
        &self,
        token: &str,
    ) -> Result<CloudAccountStatus, (TokenValidationFailure, VfsError)> {
        let tok = token.trim();
        if tok.is_empty() {
            return Err((
                TokenValidationFailure::InvalidCredentials,
                VfsError::PermissionDenied("GitHub token cannot be empty".into()),
            ));
        }
        let resp = self
            .api_get(
                &format!("{GITHUB_API_BASE}/user"),
                Some(tok),
                "application/vnd.github+json",
            )
            .map_err(|e| (TokenValidationFailure::KeepToken, e))?;
        if resp.status >= 400 {
            let kind = classify_token_status(resp.status, resp.rate_limited);
            return Err((kind, map_api_error(resp.status, &resp.body, resp.rate_limited, "/user")));
        }
        let user: ApiUser = serde_json::from_str(&resp.body).map_err(|e| {
            (
                TokenValidationFailure::KeepToken,
                VfsError::Other(format!("failed to parse GitHub user: {e}")),
            )
        })?;
        Ok(CloudAccountStatus::SignedIn {
            username: user.login,
            display_name: user.name,
            avatar_url: user.avatar_url,
        })
    }

    fn cache_repo(&self, summary: GitHubRepoSummary) {
        if let Ok(mut st) = self.state.write() {
            st.repos_cache.insert(
                (summary.owner.to_ascii_lowercase(), summary.name.to_ascii_lowercase()),
                summary,
            );
        }
    }

    fn fetch_paginated_repos(
        &self,
        first_url: String,
        token: Option<&str>,
        error_target: &str,
    ) -> Result<Vec<VfsEntry>, VfsError> {
        let user = self.current_username();
        let mut entries = Vec::new();
        let mut next_url = Some(first_url);
        for _ in 0..MAX_REPO_PAGES {
            let Some(url) = next_url.take() else {
                break;
            };
            let resp = self.api_get(&url, token, "application/vnd.github+json")?;
            if resp.status >= 400 {
                return Err(map_api_error(resp.status, &resp.body, resp.rate_limited, error_target));
            }
            let pairs = parse_repos_json(&resp.body, user.as_deref())?;
            for (summary, entry) in pairs {
                self.cache_repo(summary);
                entries.push(entry);
            }
            next_url = resp.next_link;
        }
        Ok(entries)
    }

    fn fetch_repos_for_root(&self) -> Result<Vec<VfsEntry>, VfsError> {
        let Some(token) = self.current_token() else {
            return Err(VfsError::PermissionDenied(
                "Sign in to GitHub to browse your repositories".into(),
            ));
        };
        let url = format!(
            "{GITHUB_API_BASE}/user/repos?per_page=100&sort=pushed&affiliation=owner,collaborator,organization_member"
        );
        self.fetch_paginated_repos(url, Some(&token), "github:///")
    }

    fn fetch_repos_for_owner(&self, owner: &str) -> Result<Vec<VfsEntry>, VfsError> {
        let token = self.current_token();
        let user = self.current_username();
        if token.is_some()
            && user
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(owner))
        {
            let all = self.fetch_repos_for_root()?;
            let prefix = format!("github://{}/", owner.to_ascii_lowercase());
            return Ok(all
                .into_iter()
                .filter(|e| e.uri.as_str().to_ascii_lowercase().starts_with(&prefix))
                .collect());
        }
        let enc_owner = utf8_percent_encode(owner, SEG_ENCODE_SET);
        if let Some(tok) = token.as_deref() {
            let org_url = format!("{GITHUB_API_BASE}/orgs/{enc_owner}/repos?per_page=100&sort=pushed");
            match self.fetch_paginated_repos(org_url, Some(tok), owner) {
                Ok(entries) => return Ok(entries),
                Err(VfsError::NotFound(_)) => {}
                Err(err) => return Err(err),
            }
        }
        let url = format!("{GITHUB_API_BASE}/users/{enc_owner}/repos?per_page=100&sort=pushed");
        self.fetch_paginated_repos(url, token.as_deref(), owner)
    }

    fn fetch_repo_contents(&self, owner: &str, repo: &str, path: &str) -> Result<Vec<VfsEntry>, VfsError> {
        let token = self.current_token();
        let enc_owner = utf8_percent_encode(owner, SEG_ENCODE_SET);
        let enc_repo = utf8_percent_encode(repo, SEG_ENCODE_SET);
        let url = if path.is_empty() {
            format!("{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}/contents")
        } else {
            format!(
                "{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}/contents/{}",
                encode_api_path(path)
            )
        };
        let resp = self.api_get(&url, token.as_deref(), "application/vnd.github+json")?;
        if resp.status == 404 && resp.body.to_ascii_lowercase().contains("empty") {
            return Ok(Vec::new());
        }
        if resp.status >= 400 {
            return Err(map_api_error(
                resp.status,
                &resp.body,
                resp.rate_limited,
                &format!("{owner}/{repo}/{path}"),
            ));
        }
        parse_contents_json(owner, repo, &resp.body)
    }

    fn download_file_to_cache(&self, owner: &str, repo: &str, rel_path: &str) -> Result<(PathBuf, u64), VfsError> {
        let dest = sanitize_cache_path(&self.cache_dir, owner, repo, rel_path)?;
        let enc_owner = utf8_percent_encode(owner, SEG_ENCODE_SET);
        let enc_repo = utf8_percent_encode(repo, SEG_ENCODE_SET);
        let url = format!(
            "{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}/contents/{}",
            encode_api_path(rel_path)
        );
        let token = self.current_token();
        let bytes = self.api_get_bytes(&url, token.as_deref(), Some((MAX_COPY_BYTES + 1) as usize))?;
        let len = bytes.len() as u64;
        if len > MAX_COPY_BYTES {
            return Err(VfsError::Other(
                "File exceeds 25 MB copy limit — use Clone… instead".into(),
            ));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| VfsError::Io(format!("create GitHub cache dir failed: {e}")))?;
        }
        std::fs::write(&dest, bytes)
            .map_err(|e| VfsError::Io(format!("write GitHub cached file failed: {e}")))?;
        Ok((dest, len))
    }

    fn materialize_dir_recursive(
        &self,
        owner: &str,
        repo: &str,
        rel_path: &str,
        files_copied: &mut usize,
        bytes_copied: &mut u64,
    ) -> Result<PathBuf, VfsError> {
        let local_dir = sanitize_cache_path(&self.cache_dir, owner, repo, rel_path)?;
        std::fs::create_dir_all(&local_dir)
            .map_err(|e| VfsError::Io(format!("create GitHub cache dir failed: {e}")))?;
        let entries = self.fetch_repo_contents(owner, repo, rel_path)?;
        for entry in entries {
            let child_rel = match parse_github_uri(&entry.uri) {
                Ok(GitHubPath::RepoContent { path, .. }) => path,
                _ => continue,
            };
            match entry.kind {
                FileKind::Directory => {
                    self.materialize_dir_recursive(
                        owner,
                        repo,
                        &child_rel,
                        files_copied,
                        bytes_copied,
                    )?;
                }
                FileKind::MountPoint => {
                    // Submodules are skipped during folder copy.
                }
                _ => {
                    if *files_copied >= MAX_COPY_FILES {
                        return Err(VfsError::Other(format!(
                            "Folder exceeds copy limit ({MAX_COPY_FILES} files) — use Clone… instead"
                        )));
                    }
                    let (_, len) = self.download_file_to_cache(owner, repo, &child_rel)?;
                    *files_copied += 1;
                    *bytes_copied = bytes_copied.saturating_add(len);
                    if *bytes_copied > MAX_COPY_BYTES {
                        return Err(VfsError::Other(
                            "Folder exceeds 25 MB copy limit — use Clone… instead".into(),
                        ));
                    }
                }
            }
        }
        Ok(local_dir)
    }

    fn fetch_avatar_sync(&self) -> Option<PathBuf> {
        let (username, avatar_url) = {
            let st = self.state.read().ok()?;
            match &st.status {
                CloudAccountStatus::SignedIn {
                    username,
                    avatar_url: Some(url),
                    ..
                } if !url.is_empty() => (username.clone(), url.clone()),
                _ => return None,
            }
        };
        let avatar_dir = self.cache_dir.join("_avatars");
        let stem = sanitize_avatar_stem(&username);
        for ext in ["png", "jpg", "webp"] {
            let candidate = avatar_dir.join(format!("{stem}.{ext}"));
            if let Ok(meta) = std::fs::metadata(&candidate)
                && meta.len() > 0
                && let Ok(modified) = meta.modified()
                && modified.elapsed().is_ok_and(|age| age.as_secs() < AVATAR_CACHE_TTL_SECS)
            {
                return Some(candidate);
            }
        }

        let url = avatar_sized_url(&avatar_url);
        let resp = self
            .agent
            .get(&url)
            .header("User-Agent", GITHUB_USER_AGENT)
            .call()
            .ok()?;
        if resp.status().as_u16() >= 400 {
            return None;
        }
        let ext = avatar_ext_from_content_type(
            resp.headers().get("content-type").and_then(|v| v.to_str().ok()),
        );
        let mut bytes = Vec::new();
        resp.into_body()
            .into_reader()
            .take(2 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.is_empty() {
            return None;
        }
        static AVATAR_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
        std::fs::create_dir_all(&avatar_dir).ok()?;
        let final_path = avatar_dir.join(format!("{stem}.{ext}"));
        let seq = AVATAR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = avatar_dir.join(format!("{stem}.{ext}.tmp.{}.{}", std::process::id(), seq));
        if std::fs::write(&tmp_path, &bytes).is_ok() {
            if std::fs::rename(&tmp_path, &final_path).is_ok() {
                return Some(final_path);
            }
            let _ = std::fs::remove_file(&tmp_path);
        }
        None
    }
}

fn map_api_error(status: u16, body: &str, rate_limited: bool, target: &str) -> VfsError {
    if status == 401 {
        return VfsError::PermissionDenied("GitHub token is invalid or expired".into());
    }
    if rate_limited {
        return VfsError::PermissionDenied("GitHub API rate limit exceeded — sign in or wait a moment".into());
    }
    if status == 404 {
        return VfsError::NotFound(format!("GitHub resource not found: {target}"));
    }
    let msg = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(ToOwned::to_owned))
        .unwrap_or_else(|| format!("HTTP {status}"));
    VfsError::Other(format!("GitHub API error ({status}): {msg}"))
}

fn gh_cli_token_sync() -> Option<String> {
    let out = Command::new("gh").args(["auth", "token"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if tok.is_empty() { None } else { Some(tok) }
}

fn clone_provider(p: &GitHubProvider) -> GitHubProvider {
    GitHubProvider {
        agent: p.agent.clone(),
        keyring: p.keyring.clone(),
        cache_dir: p.cache_dir.clone(),
        state: p.state.clone(),
    }
}

impl GitHubService for GitHubProvider {
    fn status(&self) -> CloudAccountStatus {
        self.state
            .read()
            .map(|s| s.status.clone())
            .unwrap_or(CloudAccountStatus::SignedOut)
    }

    fn restore_session(&self) -> BoxFuture<'_, CloudAccountStatus> {
        let this = clone_provider(self);
        Box::pin(async move {
            smol::unblock(move || {
                let Some(tok) = this.keyring.load_secret(KEYRING_SERVICE, KEYRING_ACCOUNT) else {
                    return CloudAccountStatus::SignedOut;
                };
                match this.validate_token_sync(&tok) {
                    Ok(status) => {
                        if let Ok(mut st) = this.state.write() {
                            st.token = Some(tok);
                            st.status = status.clone();
                        }
                        status
                    }
                    Err((TokenValidationFailure::InvalidCredentials, _)) => {
                        let _ = this.keyring.delete_secret(KEYRING_SERVICE, KEYRING_ACCOUNT);
                        if let Ok(mut st) = this.state.write() {
                            st.token = None;
                            st.status = CloudAccountStatus::SignedOut;
                        }
                        CloudAccountStatus::SignedOut
                    }
                    Err((TokenValidationFailure::KeepToken, err)) => {
                        tracing::warn!(%err, "failed to validate stored GitHub token (keeping keyring secret)");
                        CloudAccountStatus::SignedOut
                    }
                }
            })
            .await
        })
    }

    fn has_gh_cli_session(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move { smol::unblock(|| gh_cli_token_sync().is_some()).await })
    }

    fn sign_in_with_gh_cli(&self) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>> {
        let this = clone_provider(self);
        Box::pin(async move {
            let tok = smol::unblock(gh_cli_token_sync)
                .await
                .ok_or_else(|| {
                    VfsError::PermissionDenied("No active GitHub CLI session found (run `gh auth login`)".into())
                })?;
            this.sign_in_with_token(&tok).await
        })
    }

    fn sign_in_with_token(&self, token: &str) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>> {
        let this = clone_provider(self);
        let tok = token.trim().to_string();
        Box::pin(async move {
            smol::unblock(move || {
                let status = this.validate_token_sync(&tok).map_err(|(_, e)| e)?;
                if let Err(err) = this
                    .keyring
                    .store_secret(KEYRING_SERVICE, KEYRING_ACCOUNT, &tok)
                {
                    tracing::warn!(%err, "failed to persist GitHub token");
                }
                if let Ok(mut st) = this.state.write() {
                    st.token = Some(tok);
                    st.status = status.clone();
                    st.repos_cache.clear();
                }
                Ok(status)
            })
            .await
        })
    }

    fn sign_out(&self) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        Box::pin(async move {
            smol::unblock(move || {
                let _ = this.keyring.delete_secret(KEYRING_SERVICE, KEYRING_ACCOUNT);
                if let Ok(mut st) = this.state.write() {
                    st.token = None;
                    st.status = CloudAccountStatus::SignedOut;
                    st.repos_cache.clear();
                }
                Ok(())
            })
            .await
        })
    }

    fn repo_summary(&self, uri: &ScribaUri) -> BoxFuture<'_, Option<GitHubRepoSummary>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            let Ok(GitHubPath::RepoContent { owner, repo, .. }) = parse_github_uri(&uri) else {
                return None;
            };
            let key = (owner.to_ascii_lowercase(), repo.to_ascii_lowercase());
            if let Ok(st) = this.state.read()
                && let Some(cached) = st.repos_cache.get(&key)
            {
                return Some(cached.clone());
            }
            smol::unblock(move || {
                let token = this.current_token();
                let enc_owner = utf8_percent_encode(&owner, SEG_ENCODE_SET);
                let enc_repo = utf8_percent_encode(&repo, SEG_ENCODE_SET);
                let url = format!("{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}");
                let resp = this
                    .api_get(&url, token.as_deref(), "application/vnd.github+json")
                    .ok()?;
                if resp.status >= 400 {
                    return None;
                }
                let api_repo: ApiRepo = serde_json::from_str(&resp.body).ok()?;
                let (summary, _, _) = api_repo.into_summary();
                this.cache_repo(summary.clone());
                Some(summary)
            })
            .await
        })
    }

    fn materialize_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<PathBuf, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let GitHubPath::RepoContent { owner, repo, path } = parse_github_uri(&uri)? else {
                    return Err(VfsError::InvalidUri("not a GitHub file URI".into()));
                };
                if path.is_empty() {
                    return Err(VfsError::InvalidUri("cannot download repository root as file".into()));
                }
                let (dest, _) = this.download_file_to_cache(&owner, &repo, &path)?;
                Ok(dest)
            })
            .await
        })
    }

    fn materialize_for_copy(
        &self,
        uri: &ScribaUri,
        is_dir: bool,
    ) -> BoxFuture<'_, Result<PathBuf, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let GitHubPath::RepoContent { owner, repo, path } = parse_github_uri(&uri)? else {
                    return Err(VfsError::Other(
                        "Use Clone… for a full repository, or open it to copy files and folders"
                            .into(),
                    ));
                };
                if path.is_empty() {
                    return Err(VfsError::Other(
                        "Use Clone… for a full repository, or open it to copy files and folders"
                            .into(),
                    ));
                }
                if is_dir {
                    let target = sanitize_cache_path(&this.cache_dir, &owner, &repo, &path)?;
                    if target.exists() {
                        let _ = std::fs::remove_dir_all(&target);
                    }
                    let mut files = 0usize;
                    let mut bytes = 0u64;
                    this.materialize_dir_recursive(&owner, &repo, &path, &mut files, &mut bytes)
                } else {
                    let (dest, _) = this.download_file_to_cache(&owner, &repo, &path)?;
                    Ok(dest)
                }
            })
            .await
        })
    }

    fn fetch_avatar(&self) -> BoxFuture<'_, Option<PathBuf>> {
        let this = clone_provider(self);
        Box::pin(async move { smol::unblock(move || this.fetch_avatar_sync()).await })
    }

    fn web_url(&self, uri: &ScribaUri) -> String {
        build_web_url(uri)
    }

    fn repo_subpath(&self, uri: &ScribaUri) -> Option<String> {
        match parse_github_uri(uri).ok()? {
            GitHubPath::RepoContent { path, .. } => {
                let trimmed = path.trim_matches('/');
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            _ => None,
        }
    }
}

impl VfsProvider for GitHubProvider {
    fn supports_scheme(&self, scheme: &str) -> bool {
        scheme == "github"
    }

    fn read_dir(&self, uri: &ScribaUri) -> DirStream {
        let (tx, rx) = async_channel::bounded(4);
        let this = clone_provider(self);
        let uri = uri.clone();
        std::thread::spawn(move || {
            let res = match parse_github_uri(&uri) {
                Ok(GitHubPath::Root) => this.fetch_repos_for_root(),
                Ok(GitHubPath::Owner { owner }) => this.fetch_repos_for_owner(&owner),
                Ok(GitHubPath::RepoContent { owner, repo, path }) => {
                    this.fetch_repo_contents(&owner, &repo, &path)
                }
                Err(e) => Err(e),
            };
            let _ = tx.send_blocking(res);
        });
        rx
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || match parse_github_uri(&uri)? {
                GitHubPath::Root => Ok(VfsEntry {
                    uri,
                    name: "GitHub".into(),
                    display_name: Some("GitHub".into()),
                    kind: FileKind::Directory,
                    size: 0,
                    modified: None,
                    accessed: None,
                    created: None,
                    mime_type: Some("inode/directory".into()),
                    icon_name: None,
                    is_hidden: false,
                    is_readable: true,
                    is_writable: false,
                    unix_mode: None,
                    symlink_target: None,
                    trash_orig_path: None,
                    trash_deleted_at: None,
                }),
                GitHubPath::Owner { owner } => Ok(VfsEntry {
                    uri,
                    name: owner,
                    display_name: None,
                    kind: FileKind::Directory,
                    size: 0,
                    modified: None,
                    accessed: None,
                    created: None,
                    mime_type: Some("inode/directory".into()),
                    icon_name: None,
                    is_hidden: false,
                    is_readable: true,
                    is_writable: false,
                    unix_mode: None,
                    symlink_target: None,
                    trash_orig_path: None,
                    trash_deleted_at: None,
                }),
                GitHubPath::RepoContent { owner, repo, path } if path.is_empty() => {
                    let user = this.current_username();
                    let token = this.current_token();
                    let enc_owner = utf8_percent_encode(&owner, SEG_ENCODE_SET);
                    let enc_repo = utf8_percent_encode(&repo, SEG_ENCODE_SET);
                    let url = format!("{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}");
                    let resp =
                        this.api_get(&url, token.as_deref(), "application/vnd.github+json")?;
                    if resp.status >= 400 {
                        return Err(map_api_error(
                            resp.status,
                            &resp.body,
                            resp.rate_limited,
                            &format!("{owner}/{repo}"),
                        ));
                    }
                    let api_repo: ApiRepo = serde_json::from_str(&resp.body)
                        .map_err(|e| VfsError::Other(format!("parse repo failed: {e}")))?;
                    let (summary, bytes, modified) = api_repo.into_summary();
                    let entry = repo_to_entry(&summary, bytes, modified, user.as_deref());
                    this.cache_repo(summary);
                    Ok(entry)
                }
                GitHubPath::RepoContent { owner, repo, path } => {
                    let token = this.current_token();
                    let enc_owner = utf8_percent_encode(&owner, SEG_ENCODE_SET);
                    let enc_repo = utf8_percent_encode(&repo, SEG_ENCODE_SET);
                    let url = format!(
                        "{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}/contents/{}",
                        encode_api_path(&path)
                    );
                    let resp =
                        this.api_get(&url, token.as_deref(), "application/vnd.github+json")?;
                    if resp.status >= 400 {
                        return Err(map_api_error(
                            resp.status,
                            &resp.body,
                            resp.rate_limited,
                            &format!("{owner}/{repo}/{path}"),
                        ));
                    }
                    parse_stat_json(&uri, &owner, &repo, &path, &resp.body)
                }
            })
            .await
        })
    }

    fn create_dir(&self, _uri: &ScribaUri, _recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async {
            Err(VfsError::PermissionDenied(
                "GitHub repositories are read-only — clone locally to edit".into(),
            ))
        })
    }

    fn create_file(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async {
            Err(VfsError::PermissionDenied(
                "GitHub repositories are read-only — clone locally to edit".into(),
            ))
        })
    }

    fn rename(&self, _from: &ScribaUri, _to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async {
            Err(VfsError::PermissionDenied(
                "GitHub repositories are read-only — clone locally to edit".into(),
            ))
        })
    }

    fn delete_permanent(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        Box::pin(async {
            Err(VfsError::PermissionDenied(
                "GitHub repositories are read-only — clone locally to edit".into(),
            ))
        })
    }

    fn watch(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        Box::pin(async { Err(VfsError::Other("watch not supported for github://".into())) })
    }

    fn read_preview(
        &self,
        uri: &ScribaUri,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let GitHubPath::RepoContent { owner, repo, path } = parse_github_uri(&uri)? else {
                    return Err(VfsError::InvalidUri("cannot preview GitHub directory".into()));
                };
                if path.is_empty() {
                    return Err(VfsError::InvalidUri("cannot preview repository root".into()));
                }
                let enc_owner = utf8_percent_encode(&owner, SEG_ENCODE_SET);
                let enc_repo = utf8_percent_encode(&repo, SEG_ENCODE_SET);
                let url = format!(
                    "{GITHUB_API_BASE}/repos/{enc_owner}/{enc_repo}/contents/{}",
                    encode_api_path(&path)
                );
                let token = this.current_token();
                this.api_get_bytes(&url, token.as_deref(), Some(max_bytes))
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_uris_and_web_urls() {
        let root = ScribaUri::parse("github:///").unwrap();
        assert_eq!(parse_github_uri(&root).unwrap(), GitHubPath::Root);
        assert_eq!(build_web_url(&root), "https://github.com");

        let owner = ScribaUri::parse("github://RobertFlorin15/").unwrap();
        assert_eq!(
            parse_github_uri(&owner).unwrap(),
            GitHubPath::Owner {
                owner: "RobertFlorin15".into()
            }
        );
        assert_eq!(build_web_url(&owner), "https://github.com/RobertFlorin15");

        let repo = ScribaUri::parse("github://RobertFlorin15/Scriba").unwrap();
        assert_eq!(
            parse_github_uri(&repo).unwrap(),
            GitHubPath::RepoContent {
                owner: "RobertFlorin15".into(),
                repo: "Scriba".into(),
                path: String::new(),
            }
        );
        assert_eq!(
            build_web_url(&repo),
            "https://github.com/RobertFlorin15/Scriba"
        );

        let file = ScribaUri::parse("github://RobertFlorin15/Scriba/crates/app/My%20File.rs").unwrap();
        assert_eq!(
            parse_github_uri(&file).unwrap(),
            GitHubPath::RepoContent {
                owner: "RobertFlorin15".into(),
                repo: "Scriba".into(),
                path: "crates/app/My File.rs".into(),
            }
        );
        assert_eq!(
            build_web_url(&file),
            "https://github.com/RobertFlorin15/Scriba/blob/HEAD/crates/app/My%20File.rs"
        );

        assert!(sanitize_cache_path(Path::new("/cache"), "me", "repo", "../etc/passwd").is_err());
        assert_eq!(
            sanitize_cache_path(Path::new("/cache"), "me", "repo", "src/main.rs").unwrap(),
            PathBuf::from("/cache/me/repo/src/main.rs")
        );
    }

    #[test]
    fn parses_github_repos_and_contents_json() {
        let repos_json = r#"[
            {
                "name": "Scriba",
                "full_name": "RobertFlorin15/Scriba",
                "owner": { "login": "RobertFlorin15" },
                "description": "GPU file manager",
                "default_branch": "main",
                "clone_url": "https://github.com/RobertFlorin15/Scriba.git",
                "html_url": "https://github.com/RobertFlorin15/Scriba",
                "private": false,
                "stargazers_count": 42,
                "language": "Rust",
                "size": 128,
                "pushed_at": "2026-12-25T10:00:00Z"
            },
            {
                "name": "team-app",
                "full_name": "my-org/team-app",
                "owner": { "login": "my-org" },
                "default_branch": "develop",
                "clone_url": "https://github.com/my-org/team-app.git",
                "html_url": "https://github.com/my-org/team-app",
                "private": true,
                "size": 10
            }
        ]"#;
        let repos = parse_repos_json(repos_json, Some("RobertFlorin15")).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].1.name, "Scriba");
        assert_eq!(repos[0].1.size, 128 * 1024);
        assert!(repos[0].1.modified.is_some());
        assert_eq!(repos[0].0.stars, 42);
        assert_eq!(repos[1].1.name, "my-org/team-app");
        assert!(repos[1].0.is_private);

        let contents_json = r#"[
            { "name": ".gitignore", "path": ".gitignore", "type": "file", "size": 45 },
            { "name": "src", "path": "src", "type": "dir", "size": 0 },
            { "name": "vendor", "path": "vendor", "type": "submodule", "size": 0 }
        ]"#;
        let entries = parse_contents_json("RobertFlorin15", "Scriba", contents_json).unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_hidden);
        assert_eq!(entries[0].size, 45);
        assert_eq!(entries[1].kind, FileKind::Directory);
        assert_eq!(entries[2].kind, FileKind::MountPoint);
    }

    #[test]
    fn formats_avatar_url_and_sanitizes_stem() {
        assert_eq!(
            avatar_sized_url("https://avatars.githubusercontent.com/u/123?v=4"),
            "https://avatars.githubusercontent.com/u/123?v=4&s=64"
        );
        assert_eq!(
            avatar_sized_url("https://avatars.githubusercontent.com/u/123"),
            "https://avatars.githubusercontent.com/u/123?s=64"
        );
        assert_eq!(sanitize_avatar_stem("Robert../Florin!15"), "Robert___Florin_15");
        assert_eq!(sanitize_avatar_stem(""), "user");
        assert_eq!(avatar_ext_from_content_type(Some("image/jpeg; charset=utf-8")), "jpg");
        assert_eq!(avatar_ext_from_content_type(Some("image/webp")), "webp");
        assert_eq!(avatar_ext_from_content_type(Some("image/png")), "png");
    }

    #[test]
    fn materialize_for_copy_rejects_repo_root() {
        let provider = GitHubProvider::new();
        let repo_uri = ScribaUri::parse("github://RobertFlorin15/Scriba").unwrap();
        let err = smol::block_on(provider.materialize_for_copy(&repo_uri, true)).unwrap_err();
        assert!(err.to_string().contains("Clone"));
    }

    #[test]
    fn extracts_repo_subpath_for_subfolders_only() {
        let provider = GitHubProvider::new();
        let root = ScribaUri::parse("github:///").unwrap();
        let owner = ScribaUri::parse("github://RobertFlorin15/").unwrap();
        let repo = ScribaUri::parse("github://RobertFlorin15/Scriba").unwrap();
        let nested = ScribaUri::parse("github://RobertFlorin15/Scriba/crates/scriba-ui").unwrap();
        let spaces =
            ScribaUri::parse("github://RobertFlorin15/Scriba/dir%20with%20spaces/sub").unwrap();

        assert_eq!(provider.repo_subpath(&root), None);
        assert_eq!(provider.repo_subpath(&owner), None);
        assert_eq!(provider.repo_subpath(&repo), None);
        assert_eq!(
            provider.repo_subpath(&nested),
            Some("crates/scriba-ui".into())
        );
        assert_eq!(
            provider.repo_subpath(&spaces),
            Some("dir with spaces/sub".into())
        );
    }

    #[test]
    fn parses_next_link_header_and_distinguishes_stat_json() {
        let header = r#"<https://api.github.com/user/repos?page=2>; rel="next", <https://api.github.com/user/repos?page=5>; rel="last""#;
        assert_eq!(
            parse_next_link_header(header).as_deref(),
            Some("https://api.github.com/user/repos?page=2")
        );
        let last_only = r#"<https://api.github.com/user/repos?page=1>; rel="prev""#;
        assert_eq!(parse_next_link_header(last_only), None);

        let dir_json = r#"[
            { "name": "main.rs", "path": "src/main.rs", "type": "file", "size": 100 }
        ]"#;
        assert!(matches!(
            parse_contents_json("me", "repo", r#"{ "name": "README.md", "path": "README.md", "type": "file", "size": 10 }"#),
            Err(VfsError::InvalidUri(_))
        ));
        let dir_uri = ScribaUri::parse("github://me/repo/src").unwrap();
        let dir_entry = parse_stat_json(&dir_uri, "me", "repo", "src", dir_json).unwrap();
        assert_eq!(dir_entry.kind, FileKind::Directory);
        assert_eq!(dir_entry.name, "src");
        assert_eq!(dir_entry.uri, dir_uri);

        let file_uri = ScribaUri::parse("github://me/repo/src/main.rs").unwrap();
        let file_json = r#"{ "name": "main.rs", "path": "src/main.rs", "type": "file", "size": 123 }"#;
        let file_entry = parse_stat_json(&file_uri, "me", "repo", "src/main.rs", file_json).unwrap();
        assert_eq!(file_entry.kind, FileKind::File);
        assert_eq!(file_entry.name, "main.rs");
        assert_eq!(file_entry.size, 123);
    }

    #[test]
    fn classifies_401_vs_403_rate_limit() {
        assert_eq!(
            classify_token_status(401, false),
            TokenValidationFailure::InvalidCredentials
        );
        assert_eq!(
            classify_token_status(403, true),
            TokenValidationFailure::KeepToken
        );
        assert_eq!(
            classify_token_status(500, false),
            TokenValidationFailure::KeepToken
        );
    }
}
