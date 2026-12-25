use std::collections::HashMap;
use std::path::PathBuf;

use scriba_core::{InteropError, ScribaUri, VolumeEvent, VolumeInfo, VolumeKind};
use zbus::Connection;
use zbus::fdo::ObjectManagerProxy;
use zbus::names::OwnedInterfaceName;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const UDISKS_DEST: &str = "org.freedesktop.UDisks2";
const UDISKS_ROOT: &str = "/org/freedesktop/UDisks2";

/// Queries `org.freedesktop.UDisks2` over the system D-Bus for partitions,
/// removable drives, and encrypted LUKS volumes.
pub async fn list_udisks2_volumes() -> Result<Vec<VolumeInfo>, InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(format!("system D-Bus unavailable: {e}")))?;
    let om = ObjectManagerProxy::builder(&conn)
        .destination(UDISKS_DEST)
        .map_err(|e| InteropError::Other(e.to_string()))?
        .path(UDISKS_ROOT)
        .map_err(|e| InteropError::Other(e.to_string()))?
        .build()
        .await
        .map_err(|e| InteropError::Other(format!("UDisks2 proxy failed: {e}")))?;

    let objects = om
        .get_managed_objects()
        .await
        .map_err(|e| InteropError::Other(format!("GetManagedObjects failed: {e}")))?;

    let mut volumes = Vec::new();
    let iface_block = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Block").unwrap();
    let iface_fs = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Filesystem").unwrap();
    let iface_enc = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Encrypted").unwrap();
    let iface_drive = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive").unwrap();
    for (path, ifaces) in &objects {
        let Some(block) = ifaces.get(&iface_block) else {
            continue;
        };
        let hint_ignore = get_bool(block, "HintIgnore").unwrap_or(false);
        let hint_name = get_string(block, "HintName").unwrap_or_default();
        let has_fs = ifaces.contains_key(&iface_fs);
        let has_enc = ifaces.contains_key(&iface_enc);
        if hint_ignore || (!has_fs && !has_enc) {
            continue;
        }

        let id_label = get_string(block, "IdLabel").unwrap_or_default();
        let size = get_u64(block, "Size");
        if size == Some(0) {
            continue;
        }
        let drive_path = get_object_path(block, "Drive");
        let (drive_model, removable, ejectable) = drive_path
            .as_ref()
            .and_then(|dp| objects.get(dp))
            .and_then(|di| di.get(&iface_drive))
            .map(|drv| {
                let vendor = get_string(drv, "Vendor").unwrap_or_default();
                let model = get_string(drv, "Model").unwrap_or_default();
                let full = format!("{vendor} {model}").trim().to_string();
                let rem = get_bool(drv, "Removable").unwrap_or(false);
                let ej = get_bool(drv, "Ejectable").unwrap_or(false);
                (full, rem, ej)
            })
            .unwrap_or_else(|| (String::new(), false, false));

        let mount_path = ifaces
            .get(&iface_fs)
            .and_then(|fs_props| fs_props.get("MountPoints"))
            .and_then(extract_first_mount_point);

        // Hide OS system mounts (`/`, `/boot`, `/boot/efi`, `/home`, `/snap/*`)
        // while keeping unmounted internal data partitions just like Nautilus.
        if mount_path.as_deref().is_some_and(is_system_mount_point) {
            continue;
        }
        let mount_uri = mount_path.map(|p| ScribaUri::from_local_path(&p));

        let is_mounted = mount_uri.is_some();
        let is_locked = if has_enc {
            ifaces
                .get(&iface_enc)
                .and_then(|ep| ep.get("CleartextDevice"))
                .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
                .is_none_or(|p| p.as_str() == "/")
        } else {
            false
        };

        let label = if !hint_name.is_empty() {
            hint_name
        } else if !id_label.is_empty() {
            id_label
        } else if let Some(bytes) = size {
            format!("{} Volume", format_si_size(bytes))
        } else if !drive_model.is_empty() {
            drive_model
        } else {
            path.as_str()
                .rsplit('/')
                .next()
                .unwrap_or("Volume")
                .to_string()
        };

        let kind = if has_enc && is_locked {
            VolumeKind::EncryptedLuks
        } else if removable {
            VolumeKind::RemovableDrive
        } else {
            VolumeKind::InternalPartition
        };

        volumes.push(VolumeInfo {
            id: format!("udisks2:{}", path.as_str()),
            label,
            kind,
            icon_name: None,
            mount_uri,
            is_mounted,
            is_encrypted: has_enc,
            is_locked,
            can_eject: ejectable || removable,
            total_bytes: size,
            free_bytes: None,
        });
    }

    volumes.sort_by(|a, b| {
        a.total_bytes
            .unwrap_or(u64::MAX)
            .cmp(&b.total_bytes.unwrap_or(u64::MAX))
            .then_with(|| a.label.cmp(&b.label))
    });
    Ok(volumes)
}

/// Mounts a UDisks2 filesystem object path.
pub async fn mount_udisks2(obj_path: &str) -> Result<ScribaUri, InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    let msg = conn
        .call_method(
            Some(UDISKS_DEST),
            obj_path,
            Some("org.freedesktop.UDisks2.Filesystem"),
            "Mount",
            &(options),
        )
        .await
        .map_err(|e| InteropError::Other(format!("UDisks2 Mount failed: {e}")))?;
    let mount_path: String = msg
        .body()
        .deserialize()
        .map_err(|e| InteropError::Other(e.to_string()))?;
    Ok(ScribaUri::from_local_path(&PathBuf::from(mount_path)))
}

/// Unmounts a UDisks2 filesystem object path.
pub async fn unmount_udisks2(obj_path: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    conn.call_method(
        Some(UDISKS_DEST),
        obj_path,
        Some("org.freedesktop.UDisks2.Filesystem"),
        "Unmount",
        &(options),
    )
    .await
    .map_err(|e| InteropError::Other(format!("UDisks2 Unmount failed: {e}")))?;
    Ok(())
}

/// Safely ejects the drive backing a UDisks2 block object path.
pub async fn eject_udisks2(obj_path: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let block_proxy = zbus::Proxy::new(&conn, UDISKS_DEST, obj_path, "org.freedesktop.UDisks2.Block")
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let drive_path: OwnedObjectPath = block_proxy
        .get_property("Drive")
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    // Attempt unmount first; ignore error if already unmounted.
    let _ = unmount_udisks2(obj_path).await;
    conn.call_method(
        Some(UDISKS_DEST),
        drive_path.as_str(),
        Some("org.freedesktop.UDisks2.Drive"),
        "Eject",
        &(options),
    )
    .await
    .map_err(|e| InteropError::Other(format!("UDisks2 Eject failed: {e}")))?;
    Ok(())
}

/// Unlocks an encrypted LUKS volume via `org.freedesktop.UDisks2.Encrypted.Unlock`.
pub async fn unlock_luks_udisks2(obj_path: &str, passphrase: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    conn.call_method(
        Some(UDISKS_DEST),
        obj_path,
        Some("org.freedesktop.UDisks2.Encrypted"),
        "Unlock",
        &(passphrase, options),
    )
    .await
    .map_err(|e| InteropError::Other(format!("LUKS unlock failed: {e}")))?;
    Ok(())
}

/// Subscribes to UDisks2 ObjectManager additions/removals and emits [`VolumeEvent`].
pub fn spawn_udisks2_watcher(tx: async_channel::Sender<VolumeEvent>) {
    let _ = std::thread::Builder::new()
        .name("scriba-udisks2-watch".into())
        .spawn(move || {
            smol::block_on(async move {
                let Ok(conn) = Connection::system().await else {
                    return;
                };
                let Ok(builder) = ObjectManagerProxy::builder(&conn).destination(UDISKS_DEST) else {
                    return;
                };
                let Ok(builder) = builder.path(UDISKS_ROOT) else {
                    return;
                };
                let Ok(om) = builder.build().await else {
                    return;
                };
                let Ok(mut added) = om.receive_interfaces_added().await else {
                    return;
                };
                let Ok(mut removed) = om.receive_interfaces_removed().await else {
                    return;
                };

                loop {
                    if tx.is_closed() {
                        break;
                    }
                    let changed = smol::future::or(
                        async { smol::stream::StreamExt::next(&mut added).await.is_some() },
                        async { smol::stream::StreamExt::next(&mut removed).await.is_some() },
                    )
                    .await;
                    if !changed {
                        break;
                    }
                    if let Ok(vols) = list_udisks2_volumes().await {
                        for v in vols {
                            let _ = tx.try_send(VolumeEvent::Changed(v));
                        }
                    }
                }
            });
        });
}

fn get_string(props: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|v| String::try_from(v.clone()).ok())
}

fn get_bool(props: &HashMap<String, OwnedValue>, key: &str) -> Option<bool> {
    props.get(key).and_then(|v| bool::try_from(v.clone()).ok())
}

fn get_u64(props: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
    props.get(key).and_then(|v| u64::try_from(v.clone()).ok())
}

fn get_object_path(props: &HashMap<String, OwnedValue>, key: &str) -> Option<OwnedObjectPath> {
    props
        .get(key)
        .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
}

fn is_system_mount_point(path: &std::path::Path) -> bool {
    let s = path.to_string_lossy();
    matches!(
        s.as_ref(),
        "/" | "/boot" | "/boot/efi" | "/efi" | "/home" | "/var" | "/usr" | "/tmp"
    ) || s.starts_with("/snap/")
}

/// Formats byte sizes in base-1000 SI units matching GLib `g_format_size` / Nautilus.
pub fn format_si_size(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;
    let b = bytes as f64;
    if b >= TB {
        if b / TB >= 100.0 {
            format!("{:.0} TB", b / TB)
        } else {
            format!("{:.1} TB", b / TB)
        }
    } else if b >= GB {
        if b / GB >= 100.0 {
            format!("{:.0} GB", b / GB)
        } else {
            format!("{:.1} GB", b / GB)
        }
    } else if b >= MB {
        if b / MB >= 100.0 {
            format!("{:.0} MB", b / MB)
        } else {
            format!("{:.1} MB", b / MB)
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn extract_first_mount_point(val: &OwnedValue) -> Option<PathBuf> {
    let arr: Vec<Vec<u8>> = Vec::try_from(val.clone()).ok()?;
    let bytes = arr.first()?;
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let s = String::from_utf8_lossy(trimmed);
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_si_volume_labels_like_nautilus() {
        assert_eq!(format_si_size(2_147_483_648), "2.1 GB");
        assert_eq!(format_si_size(645_609_291_776), "646 GB");
        assert_eq!(format_si_size(1_500_000_000_000), "1.5 TB");
        assert!(is_system_mount_point(std::path::Path::new("/")));
        assert!(is_system_mount_point(std::path::Path::new("/boot/efi")));
        assert!(is_system_mount_point(std::path::Path::new("/snap/core24/1")));
        assert!(!is_system_mount_point(std::path::Path::new("/media/robert/USB")));
    }
}
