use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::DateTime;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use scriba_core::{
    BoxFuture, CloudAccountStatus, DirStream, DriveStorageQuota, FileKind, GoogleDriveService,
    ScribaUri, VfsEntry, VfsError, VfsProvider, WatchStream,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::secrets::KeyringStore;

const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";
const DRIVE_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";
const OAUTH_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const OAUTH_SCOPE: &str = "https://www.googleapis.com/auth/drive openid email profile";
const KEYRING_SERVICE: &str = "scriba-gdrive";
const KEYRING_SESSION_ACCOUNT: &str = "default";
const KEYRING_CLIENT_ACCOUNT: &str = "oauth-client";

const MAX_COPY_FILES: usize = 120;
const MAX_COPY_BYTES: u64 = 50 * 1024 * 1024;
const MAX_UPLOAD_FILES: usize = 200;
const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const GDOC_MIME: &str = "application/vnd.google-apps.document";
const GSHEET_MIME: &str = "application/vnd.google-apps.spreadsheet";
const GSLIDE_MIME: &str = "application/vnd.google-apps.presentation";
const GDRAW_MIME: &str = "application/vnd.google-apps.drawing";

const SEG_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'&')
    .add(b'+')
    .add(b'=');

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriveSection {
    MyDrive,
    Shared,
    Starred,
}

impl DriveSection {
    fn slug(self) -> &'static str {
        match self {
            Self::MyDrive => "my-drive",
            Self::Shared => "shared",
            Self::Starred => "starred",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::MyDrive => "My Drive",
            Self::Shared => "Shared with me",
            Self::Starred => "Starred",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "my-drive" => Some(Self::MyDrive),
            "shared" => Some(Self::Shared),
            "starred" => Some(Self::Starred),
            _ => None,
        }
    }

    fn default_web_url(self) -> &'static str {
        match self {
            Self::MyDrive => "https://drive.google.com/drive/my-drive",
            Self::Shared => "https://drive.google.com/drive/shared-with-me",
            Self::Starred => "https://drive.google.com/drive/starred",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GDrivePath {
    Root,
    Section {
        section: DriveSection,
        segments: Vec<String>,
    },
}

fn parse_gdrive_uri(uri: &ScribaUri) -> Result<GDrivePath, VfsError> {
    if uri.scheme() != "gdrive" {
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
    if segs.is_empty() {
        return Ok(GDrivePath::Root);
    }
    let section = DriveSection::from_slug(&segs[0])
        .ok_or_else(|| VfsError::InvalidUri(format!("unknown Google Drive section: {}", segs[0])))?;
    Ok(GDrivePath::Section {
        section,
        segments: segs[1..].to_vec(),
    })
}

fn gdrive_uri(section: DriveSection, segments: &[String]) -> ScribaUri {
    let mut raw = format!("gdrive://{}", section.slug());
    for seg in segments {
        raw.push('/');
        raw.push_str(&utf8_percent_encode(seg, SEG_ENCODE_SET).to_string());
    }
    ScribaUri::parse(&raw).unwrap_or_else(|_| ScribaUri::parse("gdrive:///").expect("valid uri"))
}

fn cache_key(uri: &ScribaUri) -> String {
    uri.as_str().trim_end_matches('/').to_string()
}

fn escape_drive_query(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('\'', "\\'")
}

fn urlencode(raw: &str) -> String {
    utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_bytes(len: usize) -> Vec<u8> {
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let mut buf = vec![0u8; len];
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    let digest = hasher.finalize();
    digest.iter().copied().cycle().take(len).collect()
}

fn generate_pkce_pair() -> (String, String) {
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(32));
    let challenge = pkce_s256_challenge(&verifier);
    (verifier, challenge)
}

fn pkce_s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn parse_google_client_json(raw: &str) -> Option<(String, String)> {
    let val: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let section = val
        .get("installed")
        .or_else(|| val.get("web"))
        .unwrap_or(&val);
    let client_id = section.get("client_id")?.as_str()?.trim();
    if client_id.is_empty() {
        return None;
    }
    let client_secret = section
        .get("client_secret")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .trim();
    Some((client_id.to_string(), client_secret.to_string()))
}

fn export_spec_for_google_apps(mime: &str, for_copy: bool) -> Option<(&'static str, &'static str)> {
    match (mime, for_copy) {
        (GDOC_MIME, false) => Some(("text/plain", ".txt")),
        (GSHEET_MIME, false) => Some(("text/csv", ".csv")),
        (GSLIDE_MIME, false) => Some(("text/plain", ".txt")),
        (GDOC_MIME, true) => Some(("application/pdf", ".pdf")),
        (GSHEET_MIME, true) => Some((
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ".xlsx",
        )),
        (GSLIDE_MIME, true) => Some((
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ".pptx",
        )),
        (GDRAW_MIME, true) => Some(("image/png", ".png")),
        _ => None,
    }
}

fn is_google_apps_non_folder(mime: &str) -> bool {
    mime.starts_with("application/vnd.google-apps.") && mime != FOLDER_MIME
}

fn sanitize_local_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "file".into()
    } else {
        trimmed.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum SessionMode {
    OAuthPkce,
    Goa,
    AccessToken,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredGDriveSession {
    mode: SessionMode,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_at_epoch: i64,
    #[serde(default)]
    email: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    goa_object_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct StoredClientCreds {
    client_id: String,
    client_secret: String,
}

#[derive(Clone, Debug)]
struct DriveNodeMeta {
    id: String,
    mime_type: String,
    web_view_link: Option<String>,
    is_dir: bool,
}

fn generate_multipart_boundary() -> String {
    let mut b = String::from("scriba_gd_");
    for byte in random_bytes(12) {
        b.push_str(&format!("{byte:02x}"));
    }
    b
}

fn invalidate_node_and_descendants(
    nodes: &mut HashMap<String, DriveNodeMeta>,
    uri: &ScribaUri,
) {
    let key = cache_key(uri);
    let prefix = format!("{key}/");
    nodes.retain(|k, _| k != &key && !k.starts_with(&prefix));
}

fn unique_local_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..10_000 {
        let alt = dir.join(format!("{stem} ({i}){ext}"));
        if !alt.exists() {
            return alt;
        }
    }
    dir.join(format!("{stem}_{}{ext}", generate_multipart_boundary()))
}

struct GDriveState {
    session: Option<StoredGDriveSession>,
    status: CloudAccountStatus,
    quota: Option<DriveStorageQuota>,
    nodes: HashMap<String, DriveNodeMeta>,
    client_creds: Option<(String, String)>,
}

/// Native Google Drive REST API v3 provider supporting `gdrive://`.
pub struct GoogleDriveProvider {
    agent: ureq::Agent,
    transfer_agent: ureq::Agent,
    keyring: KeyringStore,
    cache_dir: PathBuf,
    cancel_oauth: Arc<AtomicBool>,
    refresh_lock: Arc<Mutex<()>>,
    state: Arc<RwLock<GDriveState>>,
}

impl Default for GoogleDriveProvider {
    fn default() -> Self {
        Self::new()
    }
}

fn default_cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("scriba").join("gdrive")
}

fn clone_provider(src: &GoogleDriveProvider) -> GoogleDriveProvider {
    GoogleDriveProvider {
        agent: src.agent.clone(),
        transfer_agent: src.transfer_agent.clone(),
        keyring: src.keyring.clone(),
        cache_dir: src.cache_dir.clone(),
        cancel_oauth: src.cancel_oauth.clone(),
        refresh_lock: src.refresh_lock.clone(),
        state: src.state.clone(),
    }
}

impl GoogleDriveProvider {
    pub fn new() -> Self {
        let config = ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build();
        let transfer_config = ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .build();
        Self {
            agent: config.into(),
            transfer_agent: transfer_config.into(),
            keyring: KeyringStore::new(),
            cache_dir: default_cache_dir(),
            cancel_oauth: Arc::new(AtomicBool::new(false)),
            refresh_lock: Arc::new(Mutex::new(())),
            state: Arc::new(RwLock::new(GDriveState {
                session: None,
                status: CloudAccountStatus::SignedOut,
                quota: None,
                nodes: HashMap::new(),
                client_creds: None,
            })),
        }
    }

    fn save_session(&self, session: &StoredGDriveSession) {
        if let Ok(json) = serde_json::to_string(session) {
            let _ = self
                .keyring
                .store_secret(KEYRING_SERVICE, KEYRING_SESSION_ACCOUNT, &json);
        }
        let status = status_from_session(session);
        if let Ok(mut st) = self.state.write() {
            let account_changed = st
                .session
                .as_ref()
                .is_some_and(|prev| prev.email != session.email);
            if account_changed {
                st.nodes.clear();
                st.quota = None;
            }
            st.session = Some(session.clone());
            st.status = status;
        }
    }

    fn save_client_creds(&self, client_id: &str, client_secret: &str) {
        let creds = StoredClientCreds {
            client_id: client_id.trim().to_string(),
            client_secret: client_secret.trim().to_string(),
        };
        if let Ok(json) = serde_json::to_string(&creds) {
            let _ = self
                .keyring
                .store_secret(KEYRING_SERVICE, KEYRING_CLIENT_ACCOUNT, &json);
        }
        if let Ok(mut st) = self.state.write() {
            st.client_creds = Some((creds.client_id, creds.client_secret));
        }
    }

    fn load_client_creds(&self) -> (String, String) {
        if let Ok(id) = std::env::var("SCRIBA_GDRIVE_CLIENT_ID")
            && !id.trim().is_empty()
        {
            let secret = std::env::var("SCRIBA_GDRIVE_CLIENT_SECRET").unwrap_or_default();
            return (id.trim().to_string(), secret.trim().to_string());
        }
        if let Ok(st) = self.state.read()
            && let Some(cached) = &st.client_creds
        {
            return cached.clone();
        }
        let loaded = self
            .keyring
            .load_secret(KEYRING_SERVICE, KEYRING_CLIENT_ACCOUNT)
            .and_then(|raw| serde_json::from_str::<StoredClientCreds>(&raw).ok())
            .map(|c| (c.client_id, c.client_secret))
            .unwrap_or_default();
        if let Ok(mut st) = self.state.write() {
            st.client_creds = Some(loaded.clone());
        }
        loaded
    }

    fn ensure_access_token(&self) -> Result<String, VfsError> {
        {
            let session = self
                .state
                .read()
                .ok()
                .and_then(|s| s.session.clone())
                .ok_or_else(|| VfsError::PermissionDenied("Sign in to Google Drive first".into()))?;
            let now = unix_now();
            if !session.access_token.is_empty() && now + 60 < session.expires_at_epoch {
                return Ok(session.access_token);
            }
        }

        let _guard = self
            .refresh_lock
            .lock()
            .map_err(|_| VfsError::Other("Google Drive auth lock poisoned".into()))?;

        let mut session = self
            .state
            .read()
            .ok()
            .and_then(|s| s.session.clone())
            .ok_or_else(|| VfsError::PermissionDenied("Sign in to Google Drive first".into()))?;

        let now = unix_now();
        if !session.access_token.is_empty() && now + 60 < session.expires_at_epoch {
            return Ok(session.access_token);
        }

        match session.mode {
            SessionMode::Goa => {
                let obj_path = session.goa_object_path.clone().ok_or_else(|| {
                    VfsError::PermissionDenied("GNOME Online Accounts path missing".into())
                })?;
                let (token, expires_in) = smol::block_on(goa_get_access_token(&obj_path))
                    .map_err(VfsError::PermissionDenied)?;
                session.access_token = token.clone();
                session.expires_at_epoch = now + expires_in.max(60);
                self.save_session(&session);
                Ok(token)
            }
            SessionMode::OAuthPkce => {
                if session.refresh_token.is_empty() || session.client_id.is_empty() {
                    return Err(VfsError::PermissionDenied(
                        "Google Drive session expired — please sign in again".into(),
                    ));
                }
                let mut form: Vec<(&str, &str)> = vec![
                    ("grant_type", "refresh_token"),
                    ("client_id", &session.client_id),
                    ("refresh_token", &session.refresh_token),
                ];
                if !session.client_secret.is_empty() {
                    form.push(("client_secret", &session.client_secret));
                }
                let resp = self
                    .agent
                    .post(OAUTH_TOKEN_URL)
                    .send_form(form)
                    .map_err(|e| VfsError::Io(format!("Google token refresh failed: {e}")))?;
                let code = resp.status().as_u16();
                let body = resp
                    .into_body()
                    .read_to_string()
                    .map_err(|e| VfsError::Io(format!("reading token refresh response: {e}")))?;
                if code >= 400 {
                    return Err(VfsError::PermissionDenied(format!(
                        "Google token refresh failed (HTTP {code}) — please sign in again"
                    )));
                }
                let tok: TokenResponse = serde_json::from_str(&body)
                    .map_err(|e| VfsError::Other(format!("invalid token response: {e}")))?;
                session.access_token = tok.access_token.clone();
                session.expires_at_epoch = now + tok.expires_in.unwrap_or(3600);
                if let Some(rt) = tok.refresh_token {
                    session.refresh_token = rt;
                }
                self.save_session(&session);
                Ok(tok.access_token)
            }
            SessionMode::AccessToken => {
                if !session.access_token.is_empty() {
                    Ok(session.access_token)
                } else {
                    Err(VfsError::PermissionDenied(
                        "Google Drive token missing — please sign in again".into(),
                    ))
                }
            }
        }
    }

    fn with_token_retry<T>(
        &self,
        mut f: impl FnMut(&str) -> Result<(u16, T), VfsError>,
    ) -> Result<(u16, T), VfsError> {
        let token = self.ensure_access_token()?;
        let (status, val) = f(&token)?;
        if status != 401 {
            return Ok((status, val));
        }
        let can_refresh = {
            let _guard = self.refresh_lock.lock().ok();
            if let Ok(mut st) = self.state.write()
                && let Some(session) = st.session.as_mut()
            {
                if session.mode == SessionMode::AccessToken {
                    false
                } else {
                    if session.access_token == token {
                        session.expires_at_epoch = 0;
                    }
                    true
                }
            } else {
                false
            }
        };
        if !can_refresh {
            return Ok((status, val));
        }
        let refreshed = self.ensure_access_token()?;
        f(&refreshed)
    }

    fn api_get_json(&self, url: &str) -> Result<serde_json::Value, VfsError> {
        let (status, body) = self.with_token_retry(|token| {
            let resp = self
                .agent
                .get(url)
                .header("Authorization", &format!("Bearer {token}"))
                .header("Accept", "application/json")
                .call()
                .map_err(|e| VfsError::Io(format!("Google Drive request failed: {e}")))?;
            let status = resp.status().as_u16();
            let body = resp
                .into_body()
                .read_to_string()
                .map_err(|e| VfsError::Io(format!("reading Drive response: {e}")))?;
            Ok((status, body))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&body, status)));
        }
        serde_json::from_str(&body)
            .map_err(|e| VfsError::Other(format!("invalid Drive JSON response: {e}")))
    }

    fn api_get_bytes(
        &self,
        url: &str,
        max_bytes: Option<usize>,
    ) -> Result<(Vec<u8>, Option<String>), VfsError> {
        let client = if max_bytes.is_some() {
            &self.agent
        } else {
            &self.transfer_agent
        };
        let (status, result) = self.with_token_retry(|token| {
            let mut req = client
                .get(url)
                .header("Authorization", &format!("Bearer {token}"));
            if let Some(limit) = max_bytes {
                req = req.header("Range", &format!("bytes=0-{}", limit.saturating_sub(1)));
            }
            let resp = req
                .call()
                .map_err(|e| VfsError::Io(format!("Google Drive download failed: {e}")))?;
            let status = resp.status().as_u16();
            if status == 401 {
                return Ok((status, (Vec::new(), None, String::new())));
            }
            if status == 416 && max_bytes.is_some() {
                return Ok((status, (Vec::new(), None, String::new())));
            }
            if status >= 400 {
                let body = resp.into_body().read_to_string().unwrap_or_default();
                return Ok((status, (Vec::new(), None, body)));
            }
            let content_type = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let mut out = Vec::new();
            let reader = resp.into_body().into_reader();
            if let Some(limit) = max_bytes {
                reader
                    .take(limit as u64)
                    .read_to_end(&mut out)
                    .map_err(|e| VfsError::Io(format!("reading Drive download: {e}")))?;
            } else {
                reader
                    .take(MAX_COPY_BYTES + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| VfsError::Io(format!("reading Drive download: {e}")))?;
                if out.len() as u64 > MAX_COPY_BYTES {
                    return Err(VfsError::Other(
                        "File exceeds 50 MB download limit — download in Google Drive web".into(),
                    ));
                }
            }
            Ok((status, (out, content_type, String::new())))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status == 416 && max_bytes.is_some() {
            return Ok((Vec::new(), None));
        }
        let (out, content_type, err_body) = result;
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&err_body, status)));
        }
        Ok((out, content_type))
    }

    fn api_post_json(
        &self,
        url: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, VfsError> {
        let body = serde_json::to_string(payload)
            .map_err(|e| VfsError::Other(format!("JSON encode failed: {e}")))?;
        let (status, text) = self.with_token_retry(|token| {
            let resp = self
                .agent
                .post(url)
                .header("Authorization", &format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .send(&body)
                .map_err(|e| VfsError::Io(format!("Google Drive POST failed: {e}")))?;
            let status = resp.status().as_u16();
            let text = resp
                .into_body()
                .read_to_string()
                .map_err(|e| VfsError::Io(format!("reading Drive POST response: {e}")))?;
            Ok((status, text))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&text, status)));
        }
        serde_json::from_str(&text)
            .map_err(|e| VfsError::Other(format!("invalid Drive JSON response: {e}")))
    }

    fn api_patch_json(&self, url: &str, payload: &serde_json::Value) -> Result<(), VfsError> {
        let body = serde_json::to_string(payload)
            .map_err(|e| VfsError::Other(format!("JSON encode failed: {e}")))?;
        let (status, text) = self.with_token_retry(|token| {
            let resp = self
                .agent
                .patch(url)
                .header("Authorization", &format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .send(&body)
                .map_err(|e| VfsError::Io(format!("Google Drive PATCH failed: {e}")))?;
            let status = resp.status().as_u16();
            let text = if status >= 400 {
                resp.into_body().read_to_string().unwrap_or_default()
            } else {
                String::new()
            };
            Ok((status, text))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&text, status)));
        }
        Ok(())
    }

    fn api_delete(&self, url: &str) -> Result<(), VfsError> {
        let (status, text) = self.with_token_retry(|token| {
            let resp = self
                .agent
                .delete(url)
                .header("Authorization", &format!("Bearer {token}"))
                .call()
                .map_err(|e| VfsError::Io(format!("Google Drive DELETE failed: {e}")))?;
            let status = resp.status().as_u16();
            let text = if status >= 400 {
                resp.into_body().read_to_string().unwrap_or_default()
            } else {
                String::new()
            };
            Ok((status, text))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&text, status)));
        }
        Ok(())
    }

    fn fetch_about_with_token(&self, access_token: &str) -> Result<AboutInfo, VfsError> {
        let url = format!(
            "{DRIVE_API_BASE}/about?fields=user(displayName,emailAddress,photoLink),storageQuota(usage,limit)"
        );
        let resp = self
            .agent
            .get(&url)
            .header("Authorization", &format!("Bearer {access_token}"))
            .header("Accept", "application/json")
            .call()
            .map_err(|e| VfsError::Io(format!("Google Drive /about failed: {e}")))?;
        let status = resp.status().as_u16();
        let body = resp
            .into_body()
            .read_to_string()
            .map_err(|e| VfsError::Io(format!("reading Drive /about response: {e}")))?;
        if status >= 400 {
            return Err(VfsError::PermissionDenied(extract_google_error(
                &body, status,
            )));
        }
        parse_about_json(&body)
    }

    fn cache_node(&self, uri: &ScribaUri, meta: DriveNodeMeta) {
        if let Ok(mut st) = self.state.write() {
            st.nodes.insert(cache_key(uri), meta);
        }
    }

    fn lookup_cached_node(&self, uri: &ScribaUri) -> Option<DriveNodeMeta> {
        self.state
            .read()
            .ok()
            .and_then(|st| st.nodes.get(&cache_key(uri)).cloned())
    }

    fn resolve_node(&self, uri: &ScribaUri) -> Result<DriveNodeMeta, VfsError> {
        if let Some(cached) = self.lookup_cached_node(uri) {
            return Ok(cached);
        }
        match parse_gdrive_uri(uri)? {
            GDrivePath::Root => Err(VfsError::InvalidUri("Google Drive root has no file ID".into())),
            GDrivePath::Section { section, segments } => {
                if segments.is_empty() {
                    if section == DriveSection::MyDrive {
                        return Ok(DriveNodeMeta {
                            id: "root".into(),
                            mime_type: FOLDER_MIME.into(),
                            web_view_link: Some(section.default_web_url().into()),
                            is_dir: true,
                        });
                    }
                    return Err(VfsError::InvalidUri(format!(
                        "{} is a virtual listing",
                        section.display_name()
                    )));
                }
                match section {
                    DriveSection::MyDrive => {
                        let mut parent_id = "root".to_string();
                        let mut accum = Vec::with_capacity(segments.len());
                        let mut last_meta = None;
                        for seg in &segments {
                            let q = format!(
                                "'{parent}' in parents and name = '{name}' and trashed = false",
                                parent = escape_drive_query(&parent_id),
                                name = escape_drive_query(seg)
                            );
                            let url = format!(
                                "{DRIVE_API_BASE}/files?q={}&fields=files(id,name,mimeType,webViewLink)&pageSize=5&supportsAllDrives=true&includeItemsFromAllDrives=true",
                                urlencode(&q)
                            );
                            let json = self.api_get_json(&url)?;
                            let first = json
                                .get("files")
                                .and_then(|f| f.as_array())
                                .and_then(|arr| arr.first())
                                .ok_or_else(|| VfsError::NotFound(uri.display_path()))?;
                            let id = first
                                .get("id")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| VfsError::NotFound(uri.display_path()))?
                                .to_string();
                            let mime = first
                                .get("mimeType")
                                .and_then(|v| v.as_str())
                                .unwrap_or("application/octet-stream")
                                .to_string();
                            let web_view_link = first
                                .get("webViewLink")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned);
                            let meta = DriveNodeMeta {
                                id: id.clone(),
                                is_dir: mime == FOLDER_MIME,
                                mime_type: mime,
                                web_view_link,
                            };
                            accum.push(seg.clone());
                            self.cache_node(&gdrive_uri(section, &accum), meta.clone());
                            parent_id = id;
                            last_meta = Some(meta);
                        }
                        last_meta.ok_or_else(|| VfsError::NotFound(uri.display_path()))
                    }
                    DriveSection::Shared | DriveSection::Starred => {
                        let base_clause = if section == DriveSection::Shared {
                            "sharedWithMe = true and trashed = false"
                        } else {
                            "starred = true and trashed = false"
                        };
                        let first_name = &segments[0];
                        let q = format!(
                            "{base_clause} and name = '{}'",
                            escape_drive_query(first_name)
                        );
                        let url = format!(
                            "{DRIVE_API_BASE}/files?q={}&fields=files(id,name,mimeType,webViewLink)&pageSize=5&supportsAllDrives=true&includeItemsFromAllDrives=true",
                            urlencode(&q)
                        );
                        let json = self.api_get_json(&url)?;
                        let first = json
                            .get("files")
                            .and_then(|f| f.as_array())
                            .and_then(|arr| arr.first())
                            .ok_or_else(|| VfsError::NotFound(uri.display_path()))?;
                        let mut cur_id = first
                            .get("id")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| VfsError::NotFound(uri.display_path()))?
                            .to_string();
                        let cur_mime = first
                            .get("mimeType")
                            .and_then(|v| v.as_str())
                            .unwrap_or("application/octet-stream")
                            .to_string();
                        let mut last_meta = DriveNodeMeta {
                            id: cur_id.clone(),
                            is_dir: cur_mime == FOLDER_MIME,
                            mime_type: cur_mime,
                            web_view_link: first
                                .get("webViewLink")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned),
                        };
                        let mut accum = vec![first_name.clone()];
                        self.cache_node(&gdrive_uri(section, &accum), last_meta.clone());

                        for seg in &segments[1..] {
                            let q = format!(
                                "'{parent}' in parents and name = '{name}' and trashed = false",
                                parent = escape_drive_query(&cur_id),
                                name = escape_drive_query(seg)
                            );
                            let url = format!(
                                "{DRIVE_API_BASE}/files?q={}&fields=files(id,name,mimeType,webViewLink)&pageSize=5&supportsAllDrives=true&includeItemsFromAllDrives=true",
                                urlencode(&q)
                            );
                            let json = self.api_get_json(&url)?;
                            let item = json
                                .get("files")
                                .and_then(|f| f.as_array())
                                .and_then(|arr| arr.first())
                                .ok_or_else(|| VfsError::NotFound(uri.display_path()))?;
                            cur_id = item
                                .get("id")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| VfsError::NotFound(uri.display_path()))?
                                .to_string();
                            let mime = item
                                .get("mimeType")
                                .and_then(|v| v.as_str())
                                .unwrap_or("application/octet-stream")
                                .to_string();
                            last_meta = DriveNodeMeta {
                                id: cur_id.clone(),
                                is_dir: mime == FOLDER_MIME,
                                mime_type: mime,
                                web_view_link: item
                                    .get("webViewLink")
                                    .and_then(|v| v.as_str())
                                    .map(ToOwned::to_owned),
                            };
                            accum.push(seg.clone());
                            self.cache_node(&gdrive_uri(section, &accum), last_meta.clone());
                        }
                        Ok(last_meta)
                    }
                }
            }
        }
    }

    fn list_section_paged(
        &self,
        section: DriveSection,
        segments: &[String],
        tx: &async_channel::Sender<Result<Vec<VfsEntry>, VfsError>>,
    ) -> Result<(), VfsError> {
        let query = if segments.is_empty() {
            match section {
                DriveSection::MyDrive => "'root' in parents and trashed = false".to_string(),
                DriveSection::Shared => "sharedWithMe = true and trashed = false".to_string(),
                DriveSection::Starred => "starred = true and trashed = false".to_string(),
            }
        } else {
            let parent_meta = self.resolve_node(&gdrive_uri(section, segments))?;
            format!(
                "'{}' in parents and trashed = false",
                escape_drive_query(&parent_meta.id)
            )
        };

        let mut page_token: Option<String> = None;
        let mut used_segs: HashSet<String> = HashSet::new();
        loop {
            if tx.is_closed() {
                return Ok(());
            }
            let mut url = format!(
                "{DRIVE_API_BASE}/files?q={}&fields=nextPageToken,files(id,name,mimeType,size,modifiedTime,webViewLink,trashed)&pageSize=200&orderBy=folder,name_natural&supportsAllDrives=true&includeItemsFromAllDrives=true",
                urlencode(&query)
            );
            if let Some(ref pt) = page_token {
                url.push_str("&pageToken=");
                url.push_str(&urlencode(pt));
            }
            let json = self.api_get_json(&url)?;
            let (entries, cached_nodes) =
                parse_file_list_json_with_seen(&json, section, segments, &mut used_segs);
            if let Ok(mut st) = self.state.write() {
                for (k, meta) in cached_nodes {
                    st.nodes.insert(k, meta);
                }
            }
            if !entries.is_empty() && tx.send_blocking(Ok(entries)).is_err() {
                return Ok(());
            }
            page_token = json
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if page_token.is_none() {
                break;
            }
        }
        Ok(())
    }

    fn download_node_to_path(&self, meta: &DriveNodeMeta, name: &str, dest_dir: &Path) -> Result<PathBuf, VfsError> {
        std::fs::create_dir_all(dest_dir)
            .map_err(|e| VfsError::Io(format!("create Drive cache dir failed: {e}")))?;

        let (url, file_name) = if let Some((export_mime, ext)) = export_spec_for_google_apps(&meta.mime_type, true) {
            let safe = sanitize_local_name(name);
            let out_name = if safe.to_ascii_lowercase().ends_with(ext) {
                safe
            } else {
                format!("{safe}{ext}")
            };
            (
                format!(
                    "{DRIVE_API_BASE}/files/{}/export?mimeType={}",
                    urlencode(&meta.id),
                    urlencode(export_mime)
                ),
                out_name,
            )
        } else if is_google_apps_non_folder(&meta.mime_type) {
            return Err(VfsError::Other(
                "This Google Workspace file type cannot be downloaded directly — open it in browser".into(),
            ));
        } else {
            (
                format!(
                    "{DRIVE_API_BASE}/files/{}?alt=media&supportsAllDrives=true",
                    urlencode(&meta.id)
                ),
                sanitize_local_name(name),
            )
        };

        let (bytes, _) = self.api_get_bytes(&url, None)?;
        let out_path = unique_local_path(dest_dir, &file_name);
        std::fs::write(&out_path, bytes)
            .map_err(|e| VfsError::Io(format!("write cached Drive file failed: {e}")))?;
        Ok(out_path)
    }

    fn download_dir_recursive(
        &self,
        folder_id: &str,
        dest_dir: &Path,
        files_count: &mut usize,
        bytes_total: &mut u64,
    ) -> Result<(), VfsError> {
        std::fs::create_dir_all(dest_dir)
            .map_err(|e| VfsError::Io(format!("create folder failed: {e}")))?;
        let q = format!("'{}' in parents and trashed = false", escape_drive_query(folder_id));
        let mut page_token: Option<String> = None;
        loop {
            let mut url = format!(
                "{DRIVE_API_BASE}/files?q={}&fields=nextPageToken,files(id,name,mimeType,size)&pageSize=200&supportsAllDrives=true&includeItemsFromAllDrives=true",
                urlencode(&q)
            );
            if let Some(ref pt) = page_token {
                url.push_str("&pageToken=");
                url.push_str(&urlencode(pt));
            }
            let json = self.api_get_json(&url)?;
            if let Some(files) = json.get("files").and_then(|f| f.as_array()) {
                for item in files {
                    if *files_count >= MAX_COPY_FILES || *bytes_total >= MAX_COPY_BYTES {
                        return Err(VfsError::Other(
                            "Folder exceeds copy limit (120 files / 50 MB) — download in Google Drive web".into(),
                        ));
                    }
                    let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("file");
                    let mime = item
                        .get("mimeType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("application/octet-stream");
                    let declared_size = item
                        .get("size")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let meta = DriveNodeMeta {
                        id: id.to_string(),
                        mime_type: mime.to_string(),
                        web_view_link: None,
                        is_dir: mime == FOLDER_MIME,
                    };
                    if meta.is_dir {
                        self.download_dir_recursive(
                            id,
                            &dest_dir.join(sanitize_local_name(name)),
                            files_count,
                            bytes_total,
                        )?;
                    } else if is_google_apps_non_folder(mime)
                        && export_spec_for_google_apps(mime, true).is_none()
                    {
                        tracing::warn!(
                            name,
                            mime,
                            "skipping non-exportable Google Workspace item during folder copy"
                        );
                    } else {
                        if bytes_total.saturating_add(declared_size) > MAX_COPY_BYTES {
                            return Err(VfsError::Other(
                                "Folder exceeds copy limit (120 files / 50 MB) — download in Google Drive web".into(),
                            ));
                        }
                        let p = self.download_node_to_path(&meta, name, dest_dir)?;
                        *files_count += 1;
                        *bytes_total = bytes_total
                            .saturating_add(std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0));
                    }
                }
            }
            page_token = json
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if page_token.is_none() {
                break;
            }
        }
        Ok(())
    }

    fn upload_file_sync(&self, path: &Path, parent_id: &str) -> Result<usize, VfsError> {
        let meta = std::fs::metadata(path)
            .map_err(|e| VfsError::Io(format!("stat upload file failed: {e}")))?;
        if meta.len() > MAX_UPLOAD_FILE_BYTES {
            return Err(VfsError::Other(format!(
                "{} exceeds 100 MB upload limit",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let data = std::fs::read(path)
            .map_err(|e| VfsError::Io(format!("read upload file failed: {e}")))?;
        let (boundary, body) = build_multipart_upload_body(&name, parent_id, &data);
        let url = format!(
            "{DRIVE_UPLOAD_BASE}/files?uploadType=multipart&fields=id,name&supportsAllDrives=true"
        );
        let (status, text) = self.with_token_retry(|token| {
            let resp = self
                .transfer_agent
                .post(&url)
                .header("Authorization", &format!("Bearer {token}"))
                .header(
                    "Content-Type",
                    &format!("multipart/related; boundary={boundary}"),
                )
                .send(&body)
                .map_err(|e| VfsError::Io(format!("Google Drive upload failed: {e}")))?;
            let status = resp.status().as_u16();
            let text = if status >= 400 {
                resp.into_body().read_to_string().unwrap_or_default()
            } else {
                String::new()
            };
            Ok((status, text))
        })?;
        if status == 401 {
            return Err(VfsError::PermissionDenied(
                "Google Drive session expired — please sign in again".into(),
            ));
        }
        if status >= 400 {
            return Err(VfsError::Other(extract_google_error(&text, status)));
        }
        Ok(1)
    }

    fn upload_path_recursive(
        &self,
        path: &Path,
        parent_id: &str,
        uploaded: &mut usize,
    ) -> Result<(), VfsError> {
        if *uploaded >= MAX_UPLOAD_FILES {
            return Err(VfsError::Other(
                "Upload limit reached (200 items per paste)".into(),
            ));
        }
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| VfsError::Io(format!("stat upload path failed: {e}")))?;
        if meta.file_type().is_symlink() {
            tracing::warn!(path = %path.display(), "skipping symlink during Google Drive upload");
            return Ok(());
        }
        if meta.file_type().is_dir() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "folder".into());
            let payload = serde_json::json!({
                "name": name,
                "mimeType": FOLDER_MIME,
                "parents": [parent_id],
            });
            let created = self.api_post_json(
                &format!("{DRIVE_API_BASE}/files?fields=id&supportsAllDrives=true"),
                &payload,
            )?;
            *uploaded += 1;
            let new_id = created
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| VfsError::Other("Drive did not return created folder ID".into()))?;
            for entry in std::fs::read_dir(path)
                .map_err(|e| VfsError::Io(format!("read local dir failed: {e}")))?
            {
                let entry = entry.map_err(|e| VfsError::Io(e.to_string()))?;
                self.upload_path_recursive(&entry.path(), new_id, uploaded)?;
            }
        } else if meta.file_type().is_file() {
            *uploaded += self.upload_file_sync(path, parent_id)?;
        }
        Ok(())
    }

    fn complete_oauth_pkce(&self, client_id: &str, client_secret: &str) -> Result<CloudAccountStatus, VfsError> {
        let (parsed_id, parsed_secret);
        let (client_id, client_secret) = if client_id.trim_start().starts_with('{')
            && let Some((id, sec)) = parse_google_client_json(client_id)
        {
            parsed_id = id;
            parsed_secret = if client_secret.trim().is_empty() {
                sec
            } else {
                client_secret.trim().to_string()
            };
            (parsed_id.as_str(), parsed_secret.as_str())
        } else {
            (client_id.trim(), client_secret.trim())
        };
        if client_id.is_empty() {
            return Err(VfsError::InvalidUri("OAuth Client ID is required".into()));
        }
        self.cancel_oauth.store(false, Ordering::SeqCst);

        let (verifier, challenge) = generate_pkce_pair();
        let state_token = URL_SAFE_NO_PAD.encode(random_bytes(16));

        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| VfsError::Io(format!("failed to bind OAuth callback port: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| VfsError::Io(format!("failed to inspect callback address: {e}")))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| VfsError::Io(format!("failed setting listener nonblocking: {e}")))?;

        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let auth_url = format!(
            "{OAUTH_AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&code_challenge={}&code_challenge_method=S256&state={}",
            urlencode(client_id),
            urlencode(&redirect_uri),
            urlencode(OAUTH_SCOPE),
            urlencode(&challenge),
            urlencode(&state_token),
        );

        let _ = Command::new("xdg-open").arg(&auth_url).spawn();

        let deadline = Instant::now() + Duration::from_secs(180);
        let code = loop {
            if self.cancel_oauth.load(Ordering::SeqCst) {
                return Err(VfsError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(VfsError::Other("Google sign-in timed out after 3 minutes".into()));
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut line = String::new();
                    let mut reader = BufReader::new(&stream);
                    let _ = reader.read_line(&mut line);
                    // Drain HTTP request headers so the browser doesn't get a TCP reset.
                    let mut hdr = String::new();
                    loop {
                        hdr.clear();
                        match reader.read_line(&mut hdr) {
                            Ok(0) | Err(_) => break,
                            Ok(_) if hdr == "\r\n" || hdr == "\n" => break,
                            Ok(_) => {}
                        }
                    }
                    drop(reader);
                    let (parsed_code, parsed_state, parsed_err) = parse_oauth_callback_request(&line);
                    if parsed_state.as_deref() != Some(state_token.as_str()) {
                        let _ = write_oauth_html(
                            &mut stream,
                            "400 Bad Request",
                            "State mismatch",
                            "Please retry signing in from Scriba.",
                        );
                        continue;
                    }
                    if let Some(err) = parsed_err {
                        let _ = write_oauth_html(
                            &mut stream,
                            "400 Bad Request",
                            "Google Sign-In Cancelled",
                            &err,
                        );
                        return Err(VfsError::PermissionDenied(err));
                    }
                    if let Some(code) = parsed_code {
                        let _ = write_oauth_html(
                            &mut stream,
                            "200 OK",
                            "Connected to Scriba",
                            "Google Drive is now linked. You can close this browser tab.",
                        );
                        break code;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(VfsError::Io(format!("OAuth callback accept error: {e}"))),
            }
        };

        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect_uri),
        ];
        if !client_secret.is_empty() {
            form.push(("client_secret", client_secret));
        }
        let resp = self
            .agent
            .post(OAUTH_TOKEN_URL)
            .send_form(form)
            .map_err(|e| VfsError::Io(format!("Google token exchange failed: {e}")))?;
        let status_code = resp.status().as_u16();
        let body = resp
            .into_body()
            .read_to_string()
            .map_err(|e| VfsError::Io(format!("reading token response: {e}")))?;
        if status_code >= 400 {
            return Err(VfsError::PermissionDenied(extract_google_error(
                &body,
                status_code,
            )));
        }
        let tok: TokenResponse = serde_json::from_str(&body)
            .map_err(|e| VfsError::Other(format!("invalid OAuth token JSON: {e}")))?;

        let about = self.fetch_about_with_token(&tok.access_token)?;
        let session = StoredGDriveSession {
            mode: SessionMode::OAuthPkce,
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            access_token: tok.access_token,
            refresh_token: tok.refresh_token.unwrap_or_default(),
            expires_at_epoch: unix_now() + tok.expires_in.unwrap_or(3600),
            email: about.email,
            display_name: about.display_name,
            avatar_url: about.avatar_url,
            goa_object_path: None,
        };
        self.save_client_creds(client_id, client_secret);
        self.save_session(&session);
        if let Ok(mut st) = self.state.write() {
            st.quota = about.quota;
        }
        Ok(status_from_session(&session))
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

fn status_from_session(session: &StoredGDriveSession) -> CloudAccountStatus {
    CloudAccountStatus::SignedIn {
        username: session.email.clone(),
        display_name: session.display_name.clone(),
        avatar_url: session.avatar_url.clone(),
    }
}

fn parse_oauth_callback_request(line: &str) -> (Option<String>, Option<String>, Option<String>) {
    let path = line.split_whitespace().nth(1).unwrap_or("");
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let decoded = percent_decode_str(&v.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned();
        match k {
            "code" => code = Some(decoded),
            "state" => state = Some(decoded),
            "error" => error = Some(decoded),
            _ => {}
        }
    }
    (code, state, error)
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn write_oauth_html(stream: &mut std::net::TcpStream, status: &str, title: &str, body: &str) -> std::io::Result<()> {
    let safe_title = escape_html(title);
    let safe_body = escape_html(body);
    let html = format!(
        "<!doctype html><html><head><meta charset='utf-8'><title>{safe_title}</title>\
         <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
         background:#101315;color:#e6e8eb;font-family:system-ui,sans-serif;}}\
         .card{{padding:32px 36px;border-radius:14px;background:#14181a;border:1px solid #2a2f34;\
         max-width:420px;text-align:center;}}h1{{margin:0 0 8px;font-size:20px;}}\
         p{{margin:0;color:#8e949c;font-size:14px;line-height:1.5;}}</style></head>\
         <body><div class='card'><h1>{safe_title}</h1><p>{safe_body}</p></div></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

fn extract_google_error(body: &str, status: u16) -> String {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = json
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            return format!("Google Drive error ({status}): {msg}");
        }
        if let Some(msg) = json.get("error_description").and_then(|m| m.as_str()) {
            return format!("Google OAuth error ({status}): {msg}");
        }
        if let Some(msg) = json.get("error").and_then(|m| m.as_str()) {
            return format!("Google OAuth error ({status}): {msg}");
        }
    }
    format!("Google Drive request failed (HTTP {status})")
}

struct AboutInfo {
    email: String,
    display_name: Option<String>,
    avatar_url: Option<String>,
    quota: Option<DriveStorageQuota>,
}

fn parse_about_json(body: &str) -> Result<AboutInfo, VfsError> {
    let val: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| VfsError::Other(format!("invalid /about JSON: {e}")))?;
    let user = val.get("user");
    let email = user
        .and_then(|u| u.get("emailAddress"))
        .and_then(|v| v.as_str())
        .unwrap_or("google-user")
        .to_string();
    let display_name = user
        .and_then(|u| u.get("displayName"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let avatar_url = user
        .and_then(|u| u.get("photoLink"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let quota = val.get("storageQuota").map(|q| {
        let usage_bytes = q
            .get("usage")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let limit_bytes = q
            .get("limit")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok());
        DriveStorageQuota {
            usage_bytes,
            limit_bytes,
        }
    });
    Ok(AboutInfo {
        email,
        display_name,
        avatar_url,
        quota,
    })
}

#[cfg(test)]
fn parse_file_list_json(
    json: &serde_json::Value,
    section: DriveSection,
    parent_segments: &[String],
) -> (Vec<VfsEntry>, Vec<(String, DriveNodeMeta)>) {
    let mut seen = HashSet::new();
    parse_file_list_json_with_seen(json, section, parent_segments, &mut seen)
}

fn parse_file_list_json_with_seen(
    json: &serde_json::Value,
    section: DriveSection,
    parent_segments: &[String],
    used_segs: &mut HashSet<String>,
) -> (Vec<VfsEntry>, Vec<(String, DriveNodeMeta)>) {
    let mut entries = Vec::new();
    let mut cached = Vec::new();
    let Some(files) = json.get("files").and_then(|f| f.as_array()) else {
        return (entries, cached);
    };
    for item in files {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("untitled")
            .to_string();
        let mime = item
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("application/octet-stream")
            .to_string();
        let is_dir = mime == FOLDER_MIME;
        let size = if is_dir {
            0
        } else {
            item.get("size")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let modified = item
            .get("modifiedTime")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(std::time::SystemTime::from);
        let web_view_link = item
            .get("webViewLink")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);

        let seg_name = if used_segs.insert(name.clone()) {
            name.clone()
        } else {
            let short_id: String = id.chars().take(6).collect();
            let mut candidate = format!("{name} ({short_id})");
            let mut n = 2usize;
            while !used_segs.insert(candidate.clone()) {
                candidate = format!("{name} ({short_id}-{n})");
                n += 1;
            }
            candidate
        };
        let display_name = (seg_name != name).then(|| name.clone());

        let mut segs = parent_segments.to_vec();
        segs.push(seg_name);
        let uri = gdrive_uri(section, &segs);
        cached.push((
            cache_key(&uri),
            DriveNodeMeta {
                id: id.to_string(),
                mime_type: mime.clone(),
                web_view_link,
                is_dir,
            },
        ));
        entries.push(VfsEntry {
            uri,
            name,
            display_name,
            kind: if is_dir {
                FileKind::Directory
            } else {
                FileKind::File
            },
            size,
            modified,
            accessed: None,
            created: None,
            mime_type: Some(mime),
            icon_name: None,
            is_hidden: false,
            is_readable: true,
            is_writable: section != DriveSection::Shared,
            unix_mode: None,
            symlink_target: None,
            trash_orig_path: None,
            trash_deleted_at: None,
        });
    }
    (entries, cached)
}

fn build_multipart_upload_body(name: &str, parent_id: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = generate_multipart_boundary();
    let meta = serde_json::json!({
        "name": name,
        "parents": [parent_id],
    });
    let meta_json = meta.to_string();
    let mut body = Vec::with_capacity(meta_json.len() + data.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta_json}\r\n\
             --{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

async fn find_goa_drive_account() -> Option<(String, String)> {
    let conn = zbus::Connection::session().await.ok()?;
    let reply = conn
        .call_method(
            Some("org.gnome.OnlineAccounts"),
            "/org/gnome/OnlineAccounts",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await
        .ok()?;
    let objects: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> =
        reply.body().deserialize().ok()?;
    for (path, ifaces) in objects {
        let Some(acct) = ifaces.get("org.gnome.OnlineAccounts.Account") else {
            continue;
        };
        if !ifaces.contains_key("org.gnome.OnlineAccounts.Files") {
            continue;
        }
        let provider = acct.get("ProviderType").and_then(value_as_str);
        if provider.as_deref() != Some("google") {
            continue;
        }
        let files_disabled = acct
            .get("FilesDisabled")
            .and_then(value_as_bool)
            .unwrap_or(false);
        if files_disabled {
            continue;
        }
        let email = acct
            .get("Identity")
            .and_then(value_as_str)
            .unwrap_or_else(|| "google-account".into());
        return Some((path.as_str().to_string(), email));
    }
    None
}

async fn goa_get_access_token(obj_path: &str) -> Result<(String, i64), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("D-Bus session unavailable: {e}"))?;
    let reply = conn
        .call_method(
            Some("org.gnome.OnlineAccounts"),
            obj_path,
            Some("org.gnome.OnlineAccounts.OAuth2Based"),
            "GetAccessToken",
            &(),
        )
        .await
        .map_err(|e| format!("GNOME Online Accounts token request failed: {e}"))?;
    let (token, expires_in): (String, i32) = reply
        .body()
        .deserialize()
        .map_err(|e| format!("invalid GOA token reply: {e}"))?;
    Ok((token, expires_in as i64))
}

fn value_as_str(val: &OwnedValue) -> Option<String> {
    let mut cur: &Value<'_> = val;
    while let Value::Value(inner) = cur {
        cur = inner.as_ref();
    }
    match cur {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn value_as_bool(val: &OwnedValue) -> Option<bool> {
    let mut cur: &Value<'_> = val;
    while let Value::Value(inner) = cur {
        cur = inner.as_ref();
    }
    match cur {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

impl GoogleDriveService for GoogleDriveProvider {
    fn status(&self) -> CloudAccountStatus {
        self.state
            .read()
            .map(|s| s.status.clone())
            .unwrap_or_default()
    }

    fn restore_session(&self) -> BoxFuture<'_, CloudAccountStatus> {
        let this = clone_provider(self);
        Box::pin(async move {
            smol::unblock(move || {
                let Some(raw) = this
                    .keyring
                    .load_secret(KEYRING_SERVICE, KEYRING_SESSION_ACCOUNT)
                else {
                    return CloudAccountStatus::SignedOut;
                };
                let Ok(session) = serde_json::from_str::<StoredGDriveSession>(&raw) else {
                    return CloudAccountStatus::SignedOut;
                };
                let status = status_from_session(&session);
                if let Ok(mut st) = this.state.write() {
                    st.session = Some(session);
                    st.status = status.clone();
                }
                match this.ensure_access_token() {
                    Ok(tok) => match this.fetch_about_with_token(&tok) {
                        Ok(about) => {
                            if let Ok(mut st) = this.state.write() {
                                st.quota = about.quota;
                            }
                            status
                        }
                        Err(VfsError::PermissionDenied(_)) => {
                            if let Ok(mut st) = this.state.write() {
                                st.session = None;
                                st.status = CloudAccountStatus::SignedOut;
                                st.quota = None;
                            }
                            CloudAccountStatus::SignedOut
                        }
                        Err(_) => status,
                    },
                    Err(VfsError::PermissionDenied(_)) => {
                        if let Ok(mut st) = this.state.write() {
                            st.session = None;
                            st.status = CloudAccountStatus::SignedOut;
                            st.quota = None;
                        }
                        CloudAccountStatus::SignedOut
                    }
                    Err(_) => status,
                }
            })
            .await
        })
    }

    fn has_goa_account(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async move { find_goa_drive_account().await.map(|(_, email)| email) })
    }

    fn saved_client_credentials(&self) -> (String, String) {
        self.load_client_creds()
    }

    fn sign_in_with_goa(&self) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>> {
        let this = clone_provider(self);
        Box::pin(async move {
            let (obj_path, _) = find_goa_drive_account().await.ok_or_else(|| {
                VfsError::PermissionDenied(
                    "No GNOME Online Account with Google Files access enabled".into(),
                )
            })?;
            let (access_token, expires_in) = goa_get_access_token(&obj_path)
                .await
                .map_err(VfsError::PermissionDenied)?;
            smol::unblock(move || {
                let about = this.fetch_about_with_token(&access_token)?;
                let session = StoredGDriveSession {
                    mode: SessionMode::Goa,
                    client_id: String::new(),
                    client_secret: String::new(),
                    access_token,
                    refresh_token: String::new(),
                    expires_at_epoch: unix_now() + expires_in.max(60),
                    email: about.email,
                    display_name: about.display_name,
                    avatar_url: about.avatar_url,
                    goa_object_path: Some(obj_path),
                };
                this.save_session(&session);
                if let Ok(mut st) = this.state.write() {
                    st.quota = about.quota;
                }
                Ok(status_from_session(&session))
            })
            .await
        })
    }

    fn start_oauth_pkce_sign_in(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>> {
        let this = clone_provider(self);
        let id = client_id.to_string();
        let secret = client_secret.to_string();
        Box::pin(async move { smol::unblock(move || this.complete_oauth_pkce(&id, &secret)).await })
    }

    fn cancel_oauth_sign_in(&self) {
        self.cancel_oauth.store(true, Ordering::SeqCst);
    }

    fn sign_in_with_access_token(
        &self,
        access_token: &str,
    ) -> BoxFuture<'_, Result<CloudAccountStatus, VfsError>> {
        let this = clone_provider(self);
        let token = access_token.trim().to_string();
        Box::pin(async move {
            smol::unblock(move || {
                if token.is_empty() {
                    return Err(VfsError::InvalidUri("Access token cannot be empty".into()));
                }
                let about = this.fetch_about_with_token(&token)?;
                let session = StoredGDriveSession {
                    mode: SessionMode::AccessToken,
                    client_id: String::new(),
                    client_secret: String::new(),
                    access_token: token,
                    refresh_token: String::new(),
                    expires_at_epoch: unix_now() + 3600,
                    email: about.email,
                    display_name: about.display_name,
                    avatar_url: about.avatar_url,
                    goa_object_path: None,
                };
                this.save_session(&session);
                if let Ok(mut st) = this.state.write() {
                    st.quota = about.quota;
                }
                Ok(status_from_session(&session))
            })
            .await
        })
    }

    fn sign_out(&self) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        Box::pin(async move {
            smol::unblock(move || {
                let _ = this
                    .keyring
                    .delete_secret(KEYRING_SERVICE, KEYRING_SESSION_ACCOUNT);
                if let Ok(mut st) = this.state.write() {
                    st.session = None;
                    st.status = CloudAccountStatus::SignedOut;
                    st.quota = None;
                    st.nodes.clear();
                }
                Ok(())
            })
            .await
        })
    }

    fn storage_quota(&self) -> BoxFuture<'_, Option<DriveStorageQuota>> {
        let this = clone_provider(self);
        Box::pin(async move {
            smol::unblock(move || {
                if let Ok(tok) = this.ensure_access_token()
                    && let Ok(about) = this.fetch_about_with_token(&tok)
                {
                    if let Ok(mut st) = this.state.write() {
                        st.quota = about.quota.clone();
                    }
                    return about.quota;
                }
                this.state.read().ok().and_then(|s| s.quota.clone())
            })
            .await
        })
    }

    fn materialize_for_open(
        &self,
        uri: &ScribaUri,
    ) -> BoxFuture<'_, Result<Option<PathBuf>, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let meta = this.resolve_node(&uri)?;
                if is_google_apps_non_folder(&meta.mime_type) {
                    return Ok(None);
                }
                let name = uri.file_name().unwrap_or_else(|| "file".into());
                let dest = this.cache_dir.join("files").join(sanitize_local_name(&meta.id));
                let path = this.download_node_to_path(&meta, &name, &dest)?;
                Ok(Some(path))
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
                let parsed = parse_gdrive_uri(&uri)?;
                let (section, segments) = match parsed {
                    GDrivePath::Root => {
                        return Err(VfsError::InvalidUri("Select a file or folder to copy".into()));
                    }
                    GDrivePath::Section { section, segments } => (section, segments),
                };
                if segments.is_empty() {
                    return Err(VfsError::Other(format!(
                        "Cannot copy entire {} root — select a specific file or subfolder",
                        section.display_name()
                    )));
                }
                let meta = this.resolve_node(&uri)?;
                let name = segments.last().cloned().unwrap_or_else(|| "item".into());
                let base_dest = this.cache_dir.join("copy").join(sanitize_local_name(&meta.id));
                if is_dir || meta.is_dir {
                    let target = base_dest.join(sanitize_local_name(&name));
                    let _ = std::fs::remove_dir_all(&target);
                    let mut files = 0usize;
                    let mut bytes = 0u64;
                    this.download_dir_recursive(&meta.id, &target, &mut files, &mut bytes)?;
                    Ok(target)
                } else {
                    this.download_node_to_path(&meta, &name, &base_dest)
                }
            })
            .await
        })
    }

    fn upload_local_paths(
        &self,
        sources: &[PathBuf],
        dest_dir_uri: &ScribaUri,
    ) -> BoxFuture<'_, Result<usize, VfsError>> {
        let this = clone_provider(self);
        let sources = sources.to_vec();
        let dest = dest_dir_uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let parent_id = match parse_gdrive_uri(&dest)? {
                    GDrivePath::Root => {
                        return Err(VfsError::PermissionDenied(
                            "Open My Drive or a subfolder to upload files".into(),
                        ));
                    }
                    GDrivePath::Section { section, segments } => {
                        if segments.is_empty() && section != DriveSection::MyDrive {
                            return Err(VfsError::PermissionDenied(format!(
                                "Cannot upload directly to {} — open My Drive instead",
                                section.display_name()
                            )));
                        }
                        this.resolve_node(&dest)?.id
                    }
                };
                let mut uploaded = 0usize;
                for src in &sources {
                    this.upload_path_recursive(src, &parent_id, &mut uploaded)?;
                }
                Ok(uploaded)
            })
            .await
        })
    }

    fn trash_items(&self, uris: &[ScribaUri]) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        let uris = uris.to_vec();
        Box::pin(async move {
            smol::unblock(move || {
                for uri in uris {
                    let meta = this.resolve_node(&uri)?;
                    if meta.id == "root" {
                        return Err(VfsError::PermissionDenied(
                            "Cannot trash Google Drive root folder".into(),
                        ));
                    }
                    let url = format!(
                        "{DRIVE_API_BASE}/files/{}?supportsAllDrives=true",
                        urlencode(&meta.id)
                    );
                    this.api_patch_json(&url, &serde_json::json!({ "trashed": true }))?;
                    if let Ok(mut st) = this.state.write() {
                        invalidate_node_and_descendants(&mut st.nodes, &uri);
                    }
                }
                Ok(())
            })
            .await
        })
    }

    fn web_url(&self, uri: &ScribaUri) -> String {
        if let Some(meta) = self.lookup_cached_node(uri)
            && let Some(link) = meta.web_view_link
        {
            return link;
        }
        match parse_gdrive_uri(uri) {
            Ok(GDrivePath::Section { section, .. }) => section.default_web_url().into(),
            _ => "https://drive.google.com/drive/my-drive".into(),
        }
    }
}

impl VfsProvider for GoogleDriveProvider {
    fn supports_scheme(&self, scheme: &str) -> bool {
        scheme == "gdrive"
    }

    fn read_dir(&self, uri: &ScribaUri) -> DirStream {
        let (tx, rx) = async_channel::bounded(8);
        let this = clone_provider(self);
        let uri = uri.clone();
        std::thread::spawn(move || {
            let res: Result<(), VfsError> = match parse_gdrive_uri(&uri) {
                Ok(GDrivePath::Root) => {
                    if !this.status().is_signed_in() {
                        Err(VfsError::PermissionDenied(
                            "Sign in to Google Drive to browse files".into(),
                        ))
                    } else {
                        let entries = [DriveSection::MyDrive, DriveSection::Shared, DriveSection::Starred]
                            .into_iter()
                            .map(|sec| VfsEntry {
                                uri: gdrive_uri(sec, &[]),
                                name: sec.display_name().into(),
                                display_name: None,
                                kind: FileKind::MountPoint,
                                size: 0,
                                modified: None,
                                accessed: None,
                                created: None,
                                mime_type: Some(FOLDER_MIME.into()),
                                icon_name: None,
                                is_hidden: false,
                                is_readable: true,
                                is_writable: sec == DriveSection::MyDrive,
                                unix_mode: None,
                                symlink_target: None,
                                trash_orig_path: None,
                                trash_deleted_at: None,
                            })
                            .collect();
                        let _ = tx.send_blocking(Ok(entries));
                        Ok(())
                    }
                }
                Ok(GDrivePath::Section { section, segments }) => {
                    this.list_section_paged(section, &segments, &tx)
                }
                Err(err) => Err(err),
            };
            if let Err(err) = res {
                let _ = tx.send_blocking(Err(err));
            }
        });
        rx
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                match parse_gdrive_uri(&uri)? {
                    GDrivePath::Root => {
                        return Ok(VfsEntry {
                            uri,
                            name: "Google Drive".into(),
                            display_name: Some("Google Drive".into()),
                            kind: FileKind::Directory,
                            size: 0,
                            modified: None,
                            accessed: None,
                            created: None,
                            mime_type: Some(FOLDER_MIME.into()),
                            icon_name: None,
                            is_hidden: false,
                            is_readable: true,
                            is_writable: false,
                            unix_mode: None,
                            symlink_target: None,
                            trash_orig_path: None,
                            trash_deleted_at: None,
                        });
                    }
                    GDrivePath::Section { section, segments } if segments.is_empty() => {
                        return Ok(VfsEntry {
                            uri,
                            name: section.display_name().into(),
                            display_name: None,
                            kind: FileKind::MountPoint,
                            size: 0,
                            modified: None,
                            accessed: None,
                            created: None,
                            mime_type: Some(FOLDER_MIME.into()),
                            icon_name: None,
                            is_hidden: false,
                            is_readable: true,
                            is_writable: section == DriveSection::MyDrive,
                            unix_mode: None,
                            symlink_target: None,
                            trash_orig_path: None,
                            trash_deleted_at: None,
                        });
                    }
                    _ => {}
                }
                let meta = this.resolve_node(&uri)?;
                let url = format!(
                    "{DRIVE_API_BASE}/files/{}?fields=id,name,mimeType,size,modifiedTime,webViewLink&supportsAllDrives=true",
                    urlencode(&meta.id)
                );
                let json = this.api_get_json(&url)?;
                let name = json
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
                    .or_else(|| uri.file_name())
                    .unwrap_or_else(|| "Google Drive".into());
                let mime = json
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&meta.mime_type)
                    .to_string();
                let is_dir = mime == FOLDER_MIME;
                let size = if is_dir {
                    0
                } else {
                    json.get("size")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0)
                };
                let modified = json
                    .get("modifiedTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(std::time::SystemTime::from);
                let web_view_link = json
                    .get("webViewLink")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
                    .or(meta.web_view_link);
                this.cache_node(
                    &uri,
                    DriveNodeMeta {
                        id: meta.id,
                        mime_type: mime.clone(),
                        web_view_link,
                        is_dir,
                    },
                );
                Ok(VfsEntry {
                    uri,
                    name,
                    display_name: None,
                    kind: if is_dir {
                        FileKind::Directory
                    } else {
                        FileKind::File
                    },
                    size,
                    modified,
                    accessed: None,
                    created: None,
                    mime_type: Some(mime),
                    icon_name: None,
                    is_hidden: false,
                    is_readable: true,
                    is_writable: true,
                    unix_mode: None,
                    symlink_target: None,
                    trash_orig_path: None,
                    trash_deleted_at: None,
                })
            })
            .await
        })
    }

    fn create_dir(&self, uri: &ScribaUri, recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let GDrivePath::Section { section, segments } = parse_gdrive_uri(&uri)? else {
                    return Err(VfsError::InvalidUri(
                        "cannot create folder at Drive root".into(),
                    ));
                };
                if segments.is_empty() {
                    return Err(VfsError::InvalidUri("folder name required".into()));
                }
                let parent_meta = if recursive && section == DriveSection::MyDrive && segments.len() > 1 {
                    let mut parent_id = "root".to_string();
                    let mut accum = Vec::with_capacity(segments.len());
                    for seg in &segments[..segments.len() - 1] {
                        accum.push(seg.clone());
                        let step_uri = gdrive_uri(section, &accum);
                        match this.resolve_node(&step_uri) {
                            Ok(m) => {
                                parent_id = m.id;
                            }
                            Err(VfsError::NotFound(_)) => {
                                let payload = serde_json::json!({
                                    "name": seg,
                                    "mimeType": FOLDER_MIME,
                                    "parents": [parent_id],
                                });
                                let created = this.api_post_json(
                                    &format!("{DRIVE_API_BASE}/files?fields=id,webViewLink&supportsAllDrives=true"),
                                    &payload,
                                )?;
                                let id = created
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .ok_or_else(|| {
                                        VfsError::Other("Drive did not return created folder ID".into())
                                    })?
                                    .to_string();
                                this.cache_node(
                                    &step_uri,
                                    DriveNodeMeta {
                                        id: id.clone(),
                                        mime_type: FOLDER_MIME.into(),
                                        web_view_link: created
                                            .get("webViewLink")
                                            .and_then(|v| v.as_str())
                                            .map(ToOwned::to_owned),
                                        is_dir: true,
                                    },
                                );
                                parent_id = id;
                            }
                            Err(e) => return Err(e),
                        }
                    }
                    DriveNodeMeta {
                        id: parent_id,
                        mime_type: FOLDER_MIME.into(),
                        web_view_link: None,
                        is_dir: true,
                    }
                } else {
                    let parent = uri.parent().ok_or_else(|| {
                        VfsError::InvalidUri("cannot create folder at Drive root".into())
                    })?;
                    this.resolve_node(&parent)?
                };
                let name = segments[segments.len() - 1].clone();
                let payload = serde_json::json!({
                    "name": name,
                    "mimeType": FOLDER_MIME,
                    "parents": [parent_meta.id],
                });
                let created = this.api_post_json(
                    &format!("{DRIVE_API_BASE}/files?fields=id,webViewLink&supportsAllDrives=true"),
                    &payload,
                )?;
                if let Some(id) = created.get("id").and_then(|v| v.as_str()) {
                    this.cache_node(
                        &uri,
                        DriveNodeMeta {
                            id: id.to_string(),
                            mime_type: FOLDER_MIME.into(),
                            web_view_link: created
                                .get("webViewLink")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned),
                            is_dir: true,
                        },
                    );
                }
                Ok(())
            })
            .await
        })
    }

    fn create_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let parent = uri
                    .parent()
                    .ok_or_else(|| VfsError::InvalidUri("cannot create file at Drive root".into()))?;
                let name = uri
                    .file_name()
                    .ok_or_else(|| VfsError::InvalidUri("file name required".into()))?;
                let parent_meta = this.resolve_node(&parent)?;
                let (boundary, body) = build_multipart_upload_body(&name, &parent_meta.id, &[]);
                let url = format!(
                    "{DRIVE_UPLOAD_BASE}/files?uploadType=multipart&fields=id,webViewLink&supportsAllDrives=true"
                );
                let (status, text) = this.with_token_retry(|token| {
                    let resp = this
                        .transfer_agent
                        .post(&url)
                        .header("Authorization", &format!("Bearer {token}"))
                        .header(
                            "Content-Type",
                            &format!("multipart/related; boundary={boundary}"),
                        )
                        .send(&body)
                        .map_err(|e| VfsError::Io(format!("Google Drive create file failed: {e}")))?;
                    let status = resp.status().as_u16();
                    let text = resp.into_body().read_to_string().unwrap_or_default();
                    Ok((status, text))
                })?;
                if status == 401 {
                    return Err(VfsError::PermissionDenied(
                        "Google Drive session expired — please sign in again".into(),
                    ));
                }
                if status >= 400 {
                    return Err(VfsError::Other(extract_google_error(&text, status)));
                }
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
                    && let Some(id) = json.get("id").and_then(|v| v.as_str())
                {
                    this.cache_node(
                        &uri,
                        DriveNodeMeta {
                            id: id.to_string(),
                            mime_type: "application/octet-stream".into(),
                            web_view_link: json
                                .get("webViewLink")
                                .and_then(|v| v.as_str())
                                .map(ToOwned::to_owned),
                            is_dir: false,
                        },
                    );
                }
                Ok(())
            })
            .await
        })
    }

    fn rename(&self, from: &ScribaUri, to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        let from = from.clone();
        let to = to.clone();
        Box::pin(async move {
            smol::unblock(move || {
                if from.parent() != to.parent() {
                    return Err(VfsError::Other(
                        "Moving items across Google Drive folders is not supported yet".into(),
                    ));
                }
                let meta = this.resolve_node(&from)?;
                if meta.id == "root" {
                    return Err(VfsError::PermissionDenied(
                        "Cannot rename Google Drive root folder".into(),
                    ));
                }
                let new_name = to
                    .file_name()
                    .ok_or_else(|| VfsError::InvalidUri("target name required".into()))?;
                let url = format!(
                    "{DRIVE_API_BASE}/files/{}?supportsAllDrives=true",
                    urlencode(&meta.id)
                );
                this.api_patch_json(&url, &serde_json::json!({ "name": new_name }))?;
                if let Ok(mut st) = this.state.write() {
                    invalidate_node_and_descendants(&mut st.nodes, &from);
                    st.nodes.insert(cache_key(&to), meta);
                }
                Ok(())
            })
            .await
        })
    }

    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let this = clone_provider(self);
        let uri = uri.clone();
        Box::pin(async move {
            smol::unblock(move || {
                let meta = this.resolve_node(&uri)?;
                if meta.id == "root" {
                    return Err(VfsError::PermissionDenied(
                        "Cannot delete Google Drive root folder".into(),
                    ));
                }
                let url = format!(
                    "{DRIVE_API_BASE}/files/{}?supportsAllDrives=true",
                    urlencode(&meta.id)
                );
                this.api_delete(&url)?;
                if let Ok(mut st) = this.state.write() {
                    invalidate_node_and_descendants(&mut st.nodes, &uri);
                }
                Ok(())
            })
            .await
        })
    }

    fn watch(&self, _uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        let (_tx, rx) = async_channel::bounded(1);
        Box::pin(async move { Ok(rx) })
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
                let meta = this.resolve_node(&uri)?;
                if meta.is_dir {
                    return Err(VfsError::InvalidUri("cannot preview folder".into()));
                }
                let url = if let Some((export_mime, _)) =
                    export_spec_for_google_apps(&meta.mime_type, false)
                {
                    format!(
                        "{DRIVE_API_BASE}/files/{}/export?mimeType={}",
                        urlencode(&meta.id),
                        urlencode(export_mime)
                    )
                } else if is_google_apps_non_folder(&meta.mime_type) {
                    return Err(VfsError::Other(
                        "Preview unavailable — press Enter to open in Google Drive".into(),
                    ));
                } else {
                    format!(
                        "{DRIVE_API_BASE}/files/{}?alt=media&supportsAllDrives=true",
                        urlencode(&meta.id)
                    )
                };
                let (mut bytes, _) = this.api_get_bytes(&url, Some(max_bytes))?;
                bytes.truncate(max_bytes);
                Ok(bytes)
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gdrive_uris_and_google_apps_exports() {
        let root = ScribaUri::parse("gdrive:///").unwrap();
        assert_eq!(parse_gdrive_uri(&root).unwrap(), GDrivePath::Root);

        let my_drive = ScribaUri::parse("gdrive://my-drive/Proiecte/My%20Doc").unwrap();
        assert_eq!(
            parse_gdrive_uri(&my_drive).unwrap(),
            GDrivePath::Section {
                section: DriveSection::MyDrive,
                segments: vec!["Proiecte".into(), "My Doc".into()],
            }
        );

        let shared = ScribaUri::parse("gdrive://shared/").unwrap();
        assert_eq!(
            parse_gdrive_uri(&shared).unwrap(),
            GDrivePath::Section {
                section: DriveSection::Shared,
                segments: Vec::new(),
            }
        );

        assert_eq!(
            export_spec_for_google_apps(GDOC_MIME, false),
            Some(("text/plain", ".txt"))
        );
        assert_eq!(
            export_spec_for_google_apps(GDOC_MIME, true),
            Some(("application/pdf", ".pdf"))
        );
        assert_eq!(
            export_spec_for_google_apps(GSHEET_MIME, false),
            Some(("text/csv", ".csv"))
        );
        assert_eq!(export_spec_for_google_apps("application/pdf", true), None);
    }

    #[test]
    fn generates_valid_pkce_s256_challenge_and_parses_client_json() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );

        let installed = r#"{"installed":{"client_id":"123.apps.googleusercontent.com","client_secret":"sec-abc"}}"#;
        assert_eq!(
            parse_google_client_json(installed),
            Some(("123.apps.googleusercontent.com".into(), "sec-abc".into()))
        );
        let web = r#"{"web":{"client_id":"456.apps.googleusercontent.com"}}"#;
        assert_eq!(
            parse_google_client_json(web),
            Some(("456.apps.googleusercontent.com".into(), String::new()))
        );
        assert_eq!(parse_google_client_json("not-json"), None);
    }

    #[test]
    fn parses_drive_v3_file_list_and_about_json() {
        let about = r#"{
            "user": {"displayName":"Robert","emailAddress":"r@example.com","photoLink":"https://p"},
            "storageQuota": {"usage":"1048576","limit":"16106127360"}
        }"#;
        let about = parse_about_json(about).unwrap();
        assert_eq!(about.email, "r@example.com");
        assert_eq!(about.display_name.as_deref(), Some("Robert"));
        assert_eq!(about.avatar_url.as_deref(), Some("https://p"));
        assert_eq!(
            about.quota,
            Some(DriveStorageQuota {
                usage_bytes: 1_048_576,
                limit_bytes: Some(16_106_127_360),
            })
        );

        let files_json: serde_json::Value = serde_json::from_str(
            r#"{
                "files": [
                    {"id":"f1","name":"Docs","mimeType":"application/vnd.google-apps.folder","modifiedTime":"2026-01-01T10:00:00Z"},
                    {"id":"f2","name":"Notes 1.pdf","mimeType":"application/pdf","size":"2048","webViewLink":"https://drive.google.com/file/d/f2"}
                ]
            }"#,
        )
        .unwrap();
        let (entries, cached) = parse_file_list_json(&files_json, DriveSection::MyDrive, &[]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, FileKind::Directory);
        assert_eq!(entries[0].uri.as_str(), "gdrive://my-drive/Docs");
        assert_eq!(entries[1].size, 2048);
        assert_eq!(entries[1].uri.as_str(), "gdrive://my-drive/Notes%201.pdf");
        assert_eq!(cached.len(), 2);
        assert_eq!(
            cached[1].1.web_view_link.as_deref(),
            Some("https://drive.google.com/file/d/f2")
        );
    }

    #[test]
    fn builds_multipart_upload_body_and_escapes_drive_query() {
        assert_eq!(escape_drive_query("Bob's \\file"), "Bob\\'s \\\\file");

        let (boundary_a, body_a) = build_multipart_upload_body("hello.txt", "root", b"world");
        let (boundary_b, _) = build_multipart_upload_body("hello.txt", "root", b"world");
        assert_ne!(boundary_a, boundary_b);
        let text = String::from_utf8(body_a).unwrap();
        assert!(text.contains("\"name\":\"hello.txt\""));
        assert!(text.contains("\"parents\":[\"root\"]"));
        assert!(text.contains("world"));
        assert!(text.contains(&format!("--{boundary_a}--")));
    }

    #[test]
    fn disambiguates_duplicate_siblings_and_invalidates_descendants() {
        let files_json: serde_json::Value = serde_json::from_str(
            r#"{
                "files": [
                    {"id":"abcdef123","name":"Report.pdf","mimeType":"application/pdf","size":"100"},
                    {"id":"987654321","name":"Report.pdf","mimeType":"application/pdf","size":"200"}
                ]
            }"#,
        )
        .unwrap();
        let (entries, cached) = parse_file_list_json(&files_json, DriveSection::MyDrive, &[]);
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].uri, entries[1].uri);
        assert_eq!(cached.len(), 2);
        assert_eq!(entries[0].display_name, None);
        assert_eq!(entries[1].display_name.as_deref(), Some("Report.pdf"));

        let mut nodes = HashMap::new();
        let dir = ScribaUri::parse("gdrive://my-drive/Folder").unwrap();
        let child = ScribaUri::parse("gdrive://my-drive/Folder/sub/file.txt").unwrap();
        let sibling = ScribaUri::parse("gdrive://my-drive/Folder2").unwrap();
        for (u, id) in [(&dir, "d"), (&child, "c"), (&sibling, "s")] {
            nodes.insert(
                cache_key(u),
                DriveNodeMeta {
                    id: id.into(),
                    mime_type: FOLDER_MIME.into(),
                    web_view_link: None,
                    is_dir: true,
                },
            );
        }
        invalidate_node_and_descendants(&mut nodes, &dir);
        assert!(!nodes.contains_key(&cache_key(&dir)));
        assert!(!nodes.contains_key(&cache_key(&child)));
        assert!(nodes.contains_key(&cache_key(&sibling)));
    }

    #[test]
    fn escapes_html_in_oauth_callback() {
        assert_eq!(
            escape_html("<script>alert(\"x&y\")</script>"),
            "&lt;script&gt;alert(&quot;x&amp;y&quot;)&lt;/script&gt;"
        );
    }
}
