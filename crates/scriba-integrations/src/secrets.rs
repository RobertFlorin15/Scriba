use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

static FALLBACK_LOCK: Mutex<()> = Mutex::new(());
static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(1);

const SECRET_DEST: &str = "org.freedesktop.secrets";
const SECRET_SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SECRET_SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const DEFAULT_COLLECTION_PATH: &str = "/org/freedesktop/secrets/aliases/default";
const SECRET_COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const SECRET_ITEM_IFACE: &str = "org.freedesktop.Secret.Item";

/// Stores integration tokens in GNOME Keyring via `org.freedesktop.secrets`
/// with automatic fallback to a mode-`0600` JSON file at `~/.config/scriba/secrets.json`.
#[derive(Clone, Debug)]
pub struct KeyringStore {
    fallback_path: PathBuf,
    use_keyring: bool,
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyringStore {
    pub fn new() -> Self {
        Self {
            fallback_path: default_secrets_path(),
            use_keyring: true,
        }
    }

    #[cfg(test)]
    pub fn fallback_only(path: PathBuf) -> Self {
        Self {
            fallback_path: path,
            use_keyring: false,
        }
    }

    pub fn store_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        if self.use_keyring {
            match smol::block_on(keyring_store_async(service, account, secret)) {
                Ok(()) => {
                    // Clean up any stale fallback copy once Keyring succeeds.
                    let _ = fallback_delete(&self.fallback_path, service, account);
                    return Ok(());
                }
                Err(err) => {
                    tracing::warn!(%err, "GNOME Keyring unavailable; falling back to 0600 secrets file");
                }
            }
        }
        fallback_store(&self.fallback_path, service, account, secret)
    }

    pub fn load_secret(&self, service: &str, account: &str) -> Option<String> {
        if self.use_keyring {
            match smol::block_on(keyring_load_async(service, account)) {
                Ok(Some(secret)) if !secret.is_empty() => return Some(secret),
                Ok(_) => {}
                Err(err) => {
                    tracing::debug!(%err, "GNOME Keyring read skipped; checking fallback file");
                }
            }
        }
        fallback_load(&self.fallback_path, service, account)
    }

    pub fn delete_secret(&self, service: &str, account: &str) -> Result<(), String> {
        let mut keyring_err: Option<String> = None;
        if self.use_keyring
            && let Err(err) = smol::block_on(keyring_delete_async(service, account))
        {
            tracing::debug!(%err, "GNOME Keyring delete returned error");
            keyring_err = Some(err);
        }
        let file_res = fallback_delete(&self.fallback_path, service, account);
        match (file_res, keyring_err) {
            (Ok(()), None) => Ok(()),
            (Ok(()), Some(ke)) => Err(ke),
            (Err(e), None) => Err(e),
            (Err(e), Some(ke)) => Err(format!("{ke}; {e}")),
        }
    }
}

fn default_secrets_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty() && p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("scriba").join("secrets.json")
}

fn secret_key(service: &str, account: &str) -> String {
    format!("{service}:{account}")
}

fn make_attrs(service: &str, account: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    attrs.insert("application".into(), "scriba".into());
    attrs.insert("service".into(), service.into());
    attrs.insert("account".into(), account.into());
    attrs
}

async fn open_plain_session(conn: &zbus::Connection) -> Result<OwnedObjectPath, String> {
    let reply = conn
        .call_method(
            Some(SECRET_DEST),
            SECRET_SERVICE_PATH,
            Some(SECRET_SERVICE_IFACE),
            "OpenSession",
            &("plain", Value::from("")),
        )
        .await
        .map_err(|e| format!("OpenSession failed: {e}"))?;
    let (_output, session_path): (OwnedValue, OwnedObjectPath) = reply
        .body()
        .deserialize()
        .map_err(|e| format!("OpenSession deserialize failed: {e}"))?;
    Ok(session_path)
}

async fn keyring_store_async(service: &str, account: &str, secret: &str) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session bus failed: {e}"))?;
    let session_path = open_plain_session(&conn).await?;

    let attrs = make_attrs(service, account);
    let label = format!("Scriba ({service} / {account})");
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert("org.freedesktop.Secret.Item.Label", Value::from(label));
    props.insert(
        "org.freedesktop.Secret.Item.Attributes",
        Value::from(attrs),
    );
    let secret_struct: (OwnedObjectPath, Vec<u8>, Vec<u8>, String) = (
        session_path,
        Vec::new(),
        secret.as_bytes().to_vec(),
        "text/plain".to_string(),
    );

    let reply = conn
        .call_method(
            Some(SECRET_DEST),
            DEFAULT_COLLECTION_PATH,
            Some(SECRET_COLLECTION_IFACE),
            "CreateItem",
            &(props, secret_struct, true),
        )
        .await
        .map_err(|e| format!("CreateItem failed: {e}"))?;
    let (item_path, _prompt): (OwnedObjectPath, OwnedObjectPath) = reply
        .body()
        .deserialize()
        .map_err(|e| format!("CreateItem deserialize failed: {e}"))?;
    if item_path.as_str() == "/" {
        return Err("default keyring collection requires interactive unlock".into());
    }
    Ok(())
}

async fn keyring_load_async(service: &str, account: &str) -> Result<Option<String>, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session bus failed: {e}"))?;
    let attrs = make_attrs(service, account);
    let reply = conn
        .call_method(
            Some(SECRET_DEST),
            SECRET_SERVICE_PATH,
            Some(SECRET_SERVICE_IFACE),
            "SearchItems",
            &(attrs,),
        )
        .await
        .map_err(|e| format!("SearchItems failed: {e}"))?;
    let (unlocked, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = reply
        .body()
        .deserialize()
        .map_err(|e| format!("SearchItems deserialize failed: {e}"))?;
    let Some(first) = unlocked.into_iter().next() else {
        return Ok(None);
    };

    let session_path = open_plain_session(&conn).await?;
    let sec_reply = conn
        .call_method(
            Some(SECRET_DEST),
            SECRET_SERVICE_PATH,
            Some(SECRET_SERVICE_IFACE),
            "GetSecrets",
            &(vec![first.clone()], session_path),
        )
        .await
        .map_err(|e| format!("GetSecrets failed: {e}"))?;
    let secrets: HashMap<OwnedObjectPath, (OwnedObjectPath, Vec<u8>, Vec<u8>, String)> = sec_reply
        .body()
        .deserialize()
        .map_err(|e| format!("GetSecrets deserialize failed: {e}"))?;
    let Some((_sess, _params, bytes, _ct)) = secrets.get(&first) else {
        return Ok(None);
    };
    let val = String::from_utf8(bytes.clone()).map_err(|e| format!("secret UTF-8 error: {e}"))?;
    Ok(Some(val))
}

async fn keyring_delete_async(service: &str, account: &str) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("session bus failed: {e}"))?;
    let attrs = make_attrs(service, account);
    let reply = conn
        .call_method(
            Some(SECRET_DEST),
            SECRET_SERVICE_PATH,
            Some(SECRET_SERVICE_IFACE),
            "SearchItems",
            &(attrs,),
        )
        .await
        .map_err(|e| format!("SearchItems failed: {e}"))?;
    let (unlocked, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = reply
        .body()
        .deserialize()
        .map_err(|e| format!("SearchItems deserialize failed: {e}"))?;
    for item in unlocked {
        let _ = conn
            .call_method(
                Some(SECRET_DEST),
                item.as_str(),
                Some(SECRET_ITEM_IFACE),
                "Delete",
                &(),
            )
            .await;
    }
    Ok(())
}

fn read_fallback_map(path: &Path) -> HashMap<String, String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_fallback_map(path: &Path, map: &HashMap<String, String>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create secrets directory failed: {e}"))?;
    }
    let json = serde_json::to_string_pretty(map).map_err(|e| format!("serialize error: {e}"))?;
    let tmp_id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(
        ".secrets.scriba.{}.{}.tmp",
        std::process::id(),
        tmp_id
    ));
    let write_res = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|e| format!("create temp secrets file failed: {e}"))?;
        file.write_all(json.as_bytes())
            .map_err(|e| format!("write secrets file failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("sync secrets file failed: {e}"))?;
        drop(file);
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod 0600 secrets file failed: {e}"))?;
        std::fs::rename(&tmp_path, path)
            .map_err(|e| format!("replace secrets file failed: {e}"))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn fallback_store(path: &Path, service: &str, account: &str, secret: &str) -> Result<(), String> {
    let _guard = FALLBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut map = read_fallback_map(path);
    map.insert(secret_key(service, account), secret.to_string());
    write_fallback_map(path, &map)
}

fn fallback_load(path: &Path, service: &str, account: &str) -> Option<String> {
    let _guard = FALLBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = read_fallback_map(path);
    map.get(&secret_key(service, account))
        .filter(|s| !s.is_empty())
        .cloned()
}

fn fallback_delete(path: &Path, service: &str, account: &str) -> Result<(), String> {
    let _guard = FALLBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !path.exists() {
        return Ok(());
    }
    let mut map = read_fallback_map(path);
    if map.remove(&secret_key(service, account)).is_some() {
        if map.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            write_fallback_map(path, &map)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_file_store_round_trip_and_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secrets.json");
        let store = KeyringStore::fallback_only(path.clone());

        assert_eq!(store.load_secret("github", "token"), None);

        store.store_secret("github", "token", "ghp_first").unwrap();
        assert_eq!(
            store.load_secret("github", "token").as_deref(),
            Some("ghp_first")
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        store.store_secret("github", "token", "ghp_second").unwrap();
        assert_eq!(
            store.load_secret("github", "token").as_deref(),
            Some("ghp_second")
        );

        store.delete_secret("github", "token").unwrap();
        assert_eq!(store.load_secret("github", "token"), None);
        assert!(!path.exists());
    }
}
