use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Duration;

use scriba_core::{InteropError, ScribaUri, VolumeEvent, VolumeInfo, VolumeKind};
use smol::stream::StreamExt;
use zbus::Connection;
use zbus::fdo::ObjectManagerProxy;
use zbus::names::OwnedInterfaceName;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const UDISKS_DEST: &str = "org.freedesktop.UDisks2";
const UDISKS_ROOT: &str = "/org/freedesktop/UDisks2";

type ManagedObjects = HashMap<
    OwnedObjectPath,
    HashMap<OwnedInterfaceName, HashMap<String, OwnedValue>>,
>;

/// Queries `org.freedesktop.UDisks2` over the system D-Bus for partitions,
/// removable drives, optical drives, and encrypted LUKS volumes.
pub async fn list_udisks2_volumes() -> Result<Vec<VolumeInfo>, InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(format!("system D-Bus unavailable: {e}")))?;
    let objects = fetch_managed_objects(&conn).await?;

    let mut volumes = Vec::new();
    let iface_block = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Block").unwrap();
    let iface_fs = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Filesystem").unwrap();
    let iface_enc = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Encrypted").unwrap();
    let iface_drive = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive").unwrap();

    // Hide unlocked Encrypted backing blocks whose cleartext block exists in UDisks2
    // so the user doesn't see duplicate broken rows for the same LUKS container.
    let mut unlocked_backing_paths: HashSet<OwnedObjectPath> = HashSet::new();
    for (path, ifaces) in &objects {
        if let Some(enc) = ifaces.get(&iface_enc)
            && let Some(clear) = get_object_path(enc, "CleartextDevice")
            && clear.as_str() != "/"
            && objects.contains_key(&clear)
        {
            unlocked_backing_paths.insert(path.clone());
        }
    }

    for (path, ifaces) in &objects {
        let Some(block) = ifaces.get(&iface_block) else {
            continue;
        };
        if unlocked_backing_paths.contains(path) {
            continue;
        }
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

        let (drive_path, is_crypto_backed) =
            resolve_drive_path(path, &objects, &iface_block);
        let is_encrypted = has_enc || is_crypto_backed;

        let (drive_model, is_removable, ejectable, optical) = drive_path
            .as_ref()
            .and_then(|dp| objects.get(dp))
            .and_then(|di| di.get(&iface_drive))
            .map(|drv| {
                let vendor = get_string(drv, "Vendor").unwrap_or_default();
                let model = get_string(drv, "Model").unwrap_or_default();
                let full = format!("{vendor} {model}").trim().to_string();
                let rem = get_bool(drv, "Removable").unwrap_or(false);
                let media_rem = get_bool(drv, "MediaRemovable").unwrap_or(false);
                let ej = get_bool(drv, "Ejectable").unwrap_or(false);
                let can_power_off = get_bool(drv, "CanPowerOff").unwrap_or(false);
                let opt = get_bool(drv, "Optical").unwrap_or(false);
                let bus = get_string(drv, "ConnectionBus")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let classified_removable = rem
                    || media_rem
                    || matches!(bus.as_str(), "usb" | "sdio" | "ieee1394")
                    || can_power_off;
                (full, classified_removable, ej, opt)
            })
            .unwrap_or_else(|| (String::new(), false, false, false));

        let mount_points = ifaces
            .get(&iface_fs)
            .and_then(|fs_props| fs_props.get("MountPoints"))
            .map(extract_all_mount_points)
            .unwrap_or_default();

        // Hide OS system mounts (`/`, `/boot`, `/boot/efi`, `/home`, `/snap/*`, etc.)
        // if ANY mount point on this block belongs to the OS, while keeping `/media/*`
        // and `/run/media/*` and unmounted data partitions.
        if mount_points.iter().any(|p| is_system_mount_point(p)) {
            continue;
        }
        let mount_path = mount_points.into_iter().next();
        let free_bytes = mount_path.as_deref().and_then(query_free_bytes);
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
        } else if optical {
            VolumeKind::OpticalDrive
        } else if is_removable {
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
            is_encrypted,
            is_locked,
            can_eject: ejectable || is_removable,
            total_bytes: size,
            free_bytes,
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

/// Mounts a UDisks2 filesystem object path, following unlocked LUKS cleartext devices
/// and succeeding idempotently when already mounted.
pub async fn mount_udisks2(obj_path: &str) -> Result<ScribaUri, InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;

    let target_path = resolve_mount_target(&conn, obj_path).await;

    if let Some(existing) = current_mount_point(&conn, &target_path).await {
        return Ok(ScribaUri::from_local_path(&existing));
    }

    let options: HashMap<&str, Value<'_>> = HashMap::new();
    match conn
        .call_method(
            Some(UDISKS_DEST),
            target_path.as_str(),
            Some("org.freedesktop.UDisks2.Filesystem"),
            "Mount",
            &(options),
        )
        .await
    {
        Ok(msg) => {
            let mount_path: String = msg
                .body()
                .deserialize()
                .map_err(|e| InteropError::Other(e.to_string()))?;
            Ok(ScribaUri::from_local_path(&PathBuf::from(mount_path)))
        }
        Err(err) => {
            let err_str = err.to_string();
            if err_str.contains("AlreadyMounted")
                && let Some(existing) = current_mount_point(&conn, &target_path).await
            {
                return Ok(ScribaUri::from_local_path(&existing));
            }
            Err(InteropError::Other(format!("UDisks2 Mount failed: {err}")))
        }
    }
}

/// Unmounts a UDisks2 filesystem object path.
pub async fn unmount_udisks2(obj_path: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    unmount_udisks2_with_conn(&conn, obj_path).await
}

async fn unmount_udisks2_with_conn(conn: &Connection, obj_path: &str) -> Result<(), InteropError> {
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

/// Safely unmounts all partitions (and locks unlocked LUKS containers) on the drive backing
/// `obj_path`, then ejects or powers off the drive via `Drive.Eject` / `Drive.PowerOff`.
pub async fn eject_udisks2(obj_path: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let objects = fetch_managed_objects(&conn).await?;

    let iface_block = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Block").unwrap();
    let iface_fs = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Filesystem").unwrap();
    let iface_enc = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Encrypted").unwrap();
    let iface_drive = OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive").unwrap();

    let start_path = OwnedObjectPath::try_from(obj_path)
        .map_err(|e| InteropError::Other(format!("invalid object path: {e}")))?;
    let (drive_path, _) = resolve_drive_path(&start_path, &objects, &iface_block);

    let mut cleartext_to_unmount: Vec<OwnedObjectPath> = Vec::new();
    let mut containers_to_lock: Vec<OwnedObjectPath> = Vec::new();
    let mut regular_to_unmount: Vec<OwnedObjectPath> = Vec::new();

    if let Some(ref dp) = drive_path {
        for (path, ifaces) in &objects {
            if !ifaces.contains_key(&iface_block) {
                continue;
            }
            let (blk_drive, is_crypto) = resolve_drive_path(path, &objects, &iface_block);
            if blk_drive.as_ref() != Some(dp) {
                continue;
            }
            let is_mounted = ifaces
                .get(&iface_fs)
                .and_then(|fs_props| fs_props.get("MountPoints"))
                .is_some_and(|v| !extract_all_mount_points(v).is_empty());
            if is_mounted {
                if is_crypto {
                    cleartext_to_unmount.push(path.clone());
                } else {
                    regular_to_unmount.push(path.clone());
                }
            }
            if let Some(enc) = ifaces.get(&iface_enc)
                && let Some(clear) = get_object_path(enc, "CleartextDevice")
                && clear.as_str() != "/"
            {
                containers_to_lock.push(path.clone());
            }
        }
    } else if let Some(ifaces) = objects.get(&start_path) {
        let is_mounted = ifaces
            .get(&iface_fs)
            .and_then(|fs_props| fs_props.get("MountPoints"))
            .is_some_and(|v| !extract_all_mount_points(v).is_empty());
        if is_mounted {
            regular_to_unmount.push(start_path.clone());
        }
    }

    for p in cleartext_to_unmount {
        if let Err(err) = unmount_udisks2_with_conn(&conn, p.as_str()).await
            && !err.to_string().contains("NotMounted")
        {
            return Err(err);
        }
    }

    let options: HashMap<&str, Value<'_>> = HashMap::new();
    for p in containers_to_lock {
        if let Err(err) = conn
            .call_method(
                Some(UDISKS_DEST),
                p.as_str(),
                Some("org.freedesktop.UDisks2.Encrypted"),
                "Lock",
                &(options.clone()),
            )
            .await
        {
            return Err(InteropError::Other(format!("LUKS Lock failed: {err}")));
        }
    }

    for p in regular_to_unmount {
        if let Err(err) = unmount_udisks2_with_conn(&conn, p.as_str()).await
            && !err.to_string().contains("NotMounted")
        {
            return Err(err);
        }
    }

    let Some(dp) = drive_path else {
        return Ok(());
    };
    let (ejectable, can_power_off) = objects
        .get(&dp)
        .and_then(|di| di.get(&iface_drive))
        .map(|drv| {
            (
                get_bool(drv, "Ejectable").unwrap_or(false),
                get_bool(drv, "CanPowerOff").unwrap_or(false),
            )
        })
        .unwrap_or((false, false));

    if ejectable {
        conn.call_method(
            Some(UDISKS_DEST),
            dp.as_str(),
            Some("org.freedesktop.UDisks2.Drive"),
            "Eject",
            &(options),
        )
        .await
        .map_err(|e| InteropError::Other(format!("UDisks2 Eject failed: {e}")))?;
    } else if can_power_off {
        conn.call_method(
            Some(UDISKS_DEST),
            dp.as_str(),
            Some("org.freedesktop.UDisks2.Drive"),
            "PowerOff",
            &(options),
        )
        .await
        .map_err(|e| InteropError::Other(format!("UDisks2 PowerOff failed: {e}")))?;
    }
    Ok(())
}

/// Unlocks an encrypted LUKS volume via `org.freedesktop.UDisks2.Encrypted.Unlock`
/// and attempts to mount the resulting cleartext filesystem automatically.
pub async fn unlock_luks_udisks2(obj_path: &str, passphrase: &str) -> Result<(), InteropError> {
    let conn = Connection::system()
        .await
        .map_err(|e| InteropError::Other(e.to_string()))?;
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    let reply = conn
        .call_method(
            Some(UDISKS_DEST),
            obj_path,
            Some("org.freedesktop.UDisks2.Encrypted"),
            "Unlock",
            &(passphrase, options),
        )
        .await
        .map_err(|e| InteropError::Other(format!("LUKS unlock failed: {e}")))?;
    if let Ok(cleartext) = reply.body().deserialize::<OwnedObjectPath>()
        && cleartext.as_str() != "/"
    {
        let _ = mount_udisks2(cleartext.as_str()).await;
    }
    Ok(())
}

/// Subscribes to UDisks2 ObjectManager additions/removals and `PropertiesChanged`
/// signals, emitting debounced `Added`/`Changed`/`Removed` [`VolumeEvent`]s.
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
                let Ok(rule) = zbus::MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .sender(UDISKS_DEST)
                    .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
                    .and_then(|b| b.member("PropertiesChanged"))
                    .map(|b| b.build())
                else {
                    return;
                };
                let Ok(mut prop_changed) = zbus::MessageStream::for_match_rule(rule, &conn, None).await else {
                    return;
                };

                let mut prev_map: HashMap<String, VolumeInfo> = list_udisks2_volumes()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|v| (v.id.clone(), v))
                    .collect();

                loop {
                    if tx.is_closed() {
                        break;
                    }
                    let changed = smol::future::or(
                        smol::future::or(
                            async { added.next().await.is_some() },
                            async { removed.next().await.is_some() },
                        ),
                        async { prop_changed.next().await.is_some() },
                    )
                    .await;
                    if !changed {
                        break;
                    }

                    // Debounce bursty UDisks2 property/interface updates (e.g. plug-in + auto-mount).
                    smol::Timer::after(Duration::from_millis(100)).await;

                    if let Ok(vols) = list_udisks2_volumes().await {
                        let next_map: HashMap<String, VolumeInfo> =
                            vols.into_iter().map(|v| (v.id.clone(), v)).collect();

                        for (id, vol) in &next_map {
                            match prev_map.get(id) {
                                None => {
                                    if tx.send(VolumeEvent::Added(vol.clone())).await.is_err() {
                                        return;
                                    }
                                }
                                Some(old) if old != vol => {
                                    if tx.send(VolumeEvent::Changed(vol.clone())).await.is_err() {
                                        return;
                                    }
                                }
                                _ => {}
                            }
                        }
                        for id in prev_map.keys() {
                            if !next_map.contains_key(id)
                                && tx.send(VolumeEvent::Removed(id.clone())).await.is_err()
                            {
                                return;
                            }
                        }
                        prev_map = next_map;
                    }
                }
            });
        });
}

async fn fetch_managed_objects(conn: &Connection) -> Result<ManagedObjects, InteropError> {
    let om = ObjectManagerProxy::builder(conn)
        .destination(UDISKS_DEST)
        .map_err(|e| InteropError::Other(e.to_string()))?
        .path(UDISKS_ROOT)
        .map_err(|e| InteropError::Other(e.to_string()))?
        .build()
        .await
        .map_err(|e| InteropError::Other(format!("UDisks2 proxy failed: {e}")))?;

    om.get_managed_objects()
        .await
        .map_err(|e| InteropError::Other(format!("GetManagedObjects failed: {e}")))
}

fn resolve_drive_path(
    start: &OwnedObjectPath,
    objects: &ManagedObjects,
    iface_block: &OwnedInterfaceName,
) -> (Option<OwnedObjectPath>, bool) {
    let mut current = start.clone();
    let mut is_crypto_backed = false;
    for _ in 0..3 {
        let Some(block) = objects.get(&current).and_then(|i| i.get(iface_block)) else {
            break;
        };
        if let Some(dp) = get_object_path(block, "Drive")
            && dp.as_str() != "/"
        {
            return (Some(dp), is_crypto_backed);
        }
        if let Some(backing) = get_object_path(block, "CryptoBackingDevice")
            && backing.as_str() != "/"
            && backing != current
        {
            is_crypto_backed = true;
            current = backing;
            continue;
        }
        break;
    }
    (None, is_crypto_backed)
}

async fn resolve_mount_target(conn: &Connection, obj_path: &str) -> String {
    if let Ok(enc_proxy) = zbus::Proxy::new(
        conn,
        UDISKS_DEST,
        obj_path,
        "org.freedesktop.UDisks2.Encrypted",
    )
    .await
        && let Ok(clear) = enc_proxy.get_property::<OwnedObjectPath>("CleartextDevice").await
        && clear.as_str() != "/"
    {
        return clear.as_str().to_string();
    }
    obj_path.to_string()
}

async fn current_mount_point(conn: &Connection, obj_path: &str) -> Option<PathBuf> {
    let fs_proxy = zbus::Proxy::new(
        conn,
        UDISKS_DEST,
        obj_path,
        "org.freedesktop.UDisks2.Filesystem",
    )
    .await
    .ok()?;
    let val: OwnedValue = fs_proxy.get_property("MountPoints").await.ok()?;
    extract_all_mount_points(&val).into_iter().next()
}

fn query_free_bytes(mount_path: &std::path::Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(mount_path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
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
    if s.starts_with("/media/") || s.starts_with("/run/media/") {
        return false;
    }
    matches!(
        s.as_ref(),
        "/" | "/boot"
            | "/boot/efi"
            | "/efi"
            | "/home"
            | "/var"
            | "/usr"
            | "/tmp"
            | "/opt"
            | "/srv"
            | "/nix"
            | "/ostree"
            | "/sysroot"
    ) || s.starts_with("/snap/")
        || s.starts_with("/var/snap/")
        || s.starts_with("/opt/")
        || s.starts_with("/srv/")
        || s.starts_with("/nix/")
        || s.starts_with("/ostree/")
        || s.starts_with("/sysroot/")
        || s.starts_with("/run/user/")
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

fn extract_all_mount_points(val: &OwnedValue) -> Vec<PathBuf> {
    let Ok(arr) = Vec::<Vec<u8>>::try_from(val.clone()) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|bytes| {
            let trimmed = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(OsString::from_vec(trimmed.to_vec())))
            }
        })
        .collect()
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
        assert!(is_system_mount_point(std::path::Path::new("/var/snap/lxd/common")));
        assert!(is_system_mount_point(std::path::Path::new("/nix/store")));
        assert!(is_system_mount_point(std::path::Path::new("/run/user/1000")));
        assert!(!is_system_mount_point(std::path::Path::new("/media/robert/USB")));
        assert!(!is_system_mount_point(std::path::Path::new("/run/media/robert/USB")));
    }
}
