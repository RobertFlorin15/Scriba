use std::time::Duration;

use gio::prelude::*;
use scriba_core::{InteropError, ScribaUri, VolumeEvent, VolumeInfo, VolumeKind};

fn classify_gio_scheme(scheme: &str) -> VolumeKind {
    match scheme {
        "mtp" | "gphoto2" => VolumeKind::PhoneMtp,
        "google-drive" | "dav" | "davs" => VolumeKind::CloudAccount,
        "smb" | "sftp" | "ftp" | "ftps" | "nfs" => VolumeKind::NetworkShare,
        _ => VolumeKind::Other,
    }
}

fn volume_identifier(vol: &gio::Volume) -> Option<String> {
    vol.identifier(gio::VOLUME_IDENTIFIER_KIND_UUID)
        .or_else(|| vol.identifier(gio::VOLUME_IDENTIFIER_KIND_UNIX_DEVICE))
        .or_else(|| vol.activation_root().map(|r| r.uri()))
        .map(|g| g.to_string())
        .filter(|s| !s.is_empty())
}

fn mount_to_info(mount: &gio::Mount) -> Option<VolumeInfo> {
    if mount.is_shadowed() {
        return None;
    }
    let root = mount.root();
    let raw_uri = root.uri().to_string();
    let uri = ScribaUri::parse(&raw_uri).ok()?;
    let scheme = uri.scheme();
    if scheme == "file" {
        return None;
    }
    let icon_name = IconExt::to_string(&mount.icon()).map(|g| g.to_string());
    Some(VolumeInfo {
        id: format!("gio:{raw_uri}"),
        label: mount.name().to_string(),
        kind: classify_gio_scheme(scheme),
        icon_name,
        mount_uri: Some(uri),
        is_mounted: true,
        is_encrypted: false,
        is_locked: false,
        can_eject: mount.can_eject(),
        total_bytes: None,
        free_bytes: None,
    })
}

fn volume_to_info(vol: &gio::Volume) -> Option<VolumeInfo> {
    if vol.get_mount().is_some() {
        return None;
    }
    // Skip local block volumes already covered by UDisks2.
    if vol.identifier(gio::VOLUME_IDENTIFIER_KIND_UNIX_DEVICE).is_some() {
        return None;
    }
    let ident = volume_identifier(vol)?;
    let root_uri = vol
        .activation_root()
        .map(|r| r.uri().to_string())
        .and_then(|u| ScribaUri::parse(&u).ok());
    let scheme = root_uri.as_ref().map_or("", ScribaUri::scheme);
    if scheme == "file" {
        return None;
    }
    let icon_name = IconExt::to_string(&vol.icon()).map(|g| g.to_string());
    Some(VolumeInfo {
        id: format!("gio-vol:{ident}"),
        label: vol.name().to_string(),
        kind: classify_gio_scheme(scheme),
        icon_name,
        mount_uri: None,
        is_mounted: false,
        is_encrypted: false,
        is_locked: false,
        can_eject: vol.can_eject(),
        total_bytes: None,
        free_bytes: None,
    })
}

/// Queries `gio::VolumeMonitor` for mounted GVfs remote shares, MTP phones,
/// cloud accounts, and unmounted non-local volumes.
pub fn list_gio_mounts() -> Vec<VolumeInfo> {
    let monitor = gio::VolumeMonitor::get();
    let mut out = Vec::new();
    for mount in monitor.mounts() {
        if let Some(info) = mount_to_info(&mount) {
            out.push(info);
        }
    }
    for vol in monitor.volumes() {
        if let Some(info) = volume_to_info(&vol) {
            out.push(info);
        }
    }
    out
}

/// Mounts an unmounted GIO volume by its `gio-vol:` identifier suffix.
pub fn mount_gio_volume(ident: &str) -> Result<ScribaUri, InteropError> {
    let ctx = glib::MainContext::new();
    ctx.block_on(async {
        let monitor = gio::VolumeMonitor::get();
        let vol = monitor
            .volumes()
            .into_iter()
            .find(|v| volume_identifier(v).as_deref() == Some(ident))
            .ok_or_else(|| InteropError::NotFound(format!("GIO volume not found: {ident}")))?;
        if let Some(existing) = vol.get_mount() {
            return ScribaUri::parse(&existing.root().uri())
                .map_err(|e| InteropError::Other(e.to_string()));
        }
        vol.mount_future(gio::MountMountFlags::NONE, gio::MountOperation::NONE)
            .await
            .map_err(|e| InteropError::Other(format!("GIO mount failed: {e}")))?;
        let mount = vol
            .get_mount()
            .ok_or_else(|| InteropError::Other("GIO volume mounted without mount root".into()))?;
        ScribaUri::parse(&mount.root().uri()).map_err(|e| InteropError::Other(e.to_string()))
    })
}

/// Unmounts a mounted GIO share/device by its `gio:` URI suffix.
pub fn unmount_gio_mount(uri_str: &str) -> Result<(), InteropError> {
    let ctx = glib::MainContext::new();
    ctx.block_on(async {
        let monitor = gio::VolumeMonitor::get();
        let mount = monitor
            .mounts()
            .into_iter()
            .find(|m| m.root().uri() == uri_str)
            .ok_or_else(|| InteropError::NotFound(format!("GIO mount not found: {uri_str}")))?;
        mount
            .unmount_with_operation_future(
                gio::MountUnmountFlags::NONE,
                gio::MountOperation::NONE,
            )
            .await
            .map_err(|e| InteropError::Other(format!("GIO unmount failed: {e}")))
    })
}

/// Ejects a mounted GIO share/device (falling back to unmount when not ejectable).
pub fn eject_gio_mount(uri_str: &str) -> Result<(), InteropError> {
    let ctx = glib::MainContext::new();
    ctx.block_on(async {
        let monitor = gio::VolumeMonitor::get();
        let mount = monitor
            .mounts()
            .into_iter()
            .find(|m| m.root().uri() == uri_str)
            .ok_or_else(|| InteropError::NotFound(format!("GIO mount not found: {uri_str}")))?;
        if mount.can_eject() {
            mount
                .eject_with_operation_future(
                    gio::MountUnmountFlags::NONE,
                    gio::MountOperation::NONE,
                )
                .await
                .map_err(|e| InteropError::Other(format!("GIO eject failed: {e}")))
        } else {
            mount
                .unmount_with_operation_future(
                    gio::MountUnmountFlags::NONE,
                    gio::MountOperation::NONE,
                )
                .await
                .map_err(|e| InteropError::Other(format!("GIO unmount failed: {e}")))
        }
    })
}

/// Watches `gio::VolumeMonitor` on a dedicated GLib `MainLoop` thread and emits [`VolumeEvent`]s.
pub fn spawn_gio_volume_watcher(tx: async_channel::Sender<VolumeEvent>) {
    let _ = std::thread::Builder::new()
        .name("scriba-gio-vol-watch".into())
        .spawn(move || {
            let ctx = glib::MainContext::new();
            let main_loop = glib::MainLoop::new(Some(&ctx), false);
            let _ = ctx.with_thread_default(|| {
                let monitor = gio::VolumeMonitor::get();

                let tx_ma = tx.clone();
                let _h1 = monitor.connect_mount_added(move |_mon, mount| {
                    if let Some(info) = mount_to_info(mount) {
                        let _ = tx_ma.try_send(VolumeEvent::Added(info));
                    }
                });
                let tx_mr = tx.clone();
                let _h2 = monitor.connect_mount_removed(move |_mon, mount| {
                    let raw = mount.root().uri().to_string();
                    if !raw.starts_with("file://") {
                        let _ = tx_mr.try_send(VolumeEvent::Removed(format!("gio:{raw}")));
                    }
                });
                let tx_mc = tx.clone();
                let _h3 = monitor.connect_mount_changed(move |_mon, mount| {
                    if let Some(info) = mount_to_info(mount) {
                        let _ = tx_mc.try_send(VolumeEvent::Changed(info));
                    }
                });
                let tx_va = tx.clone();
                let _h4 = monitor.connect_volume_added(move |_mon, vol| {
                    if let Some(info) = volume_to_info(vol) {
                        let _ = tx_va.try_send(VolumeEvent::Added(info));
                    }
                });
                let tx_vr = tx.clone();
                let _h5 = monitor.connect_volume_removed(move |_mon, vol| {
                    if let Some(ident) = volume_identifier(vol) {
                        let _ = tx_vr.try_send(VolumeEvent::Removed(format!("gio-vol:{ident}")));
                    }
                });
                let tx_vc = tx.clone();
                let _h6 = monitor.connect_volume_changed(move |_mon, vol| {
                    if let Some(info) = volume_to_info(vol) {
                        let _ = tx_vc.try_send(VolumeEvent::Changed(info));
                    }
                });

                let loop_quit = main_loop.clone();
                ctx.spawn_local(async move {
                    while !tx.is_closed() {
                        glib::timeout_future(Duration::from_secs(2)).await;
                    }
                    loop_quit.quit();
                });

                main_loop.run();
            });
        });
}
