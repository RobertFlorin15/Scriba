use gio::prelude::*;
use scriba_core::{ScribaUri, VolumeInfo, VolumeKind};

/// Queries `gio::VolumeMonitor` for mounted GVfs remote shares, MTP phones, and cloud accounts.
pub fn list_gio_mounts() -> Vec<VolumeInfo> {
    let monitor = gio::VolumeMonitor::get();
    let mut out = Vec::new();
    for mount in monitor.mounts() {
        let root = mount.root();
        let raw_uri = root.uri().to_string();
        let Ok(uri) = ScribaUri::parse(&raw_uri) else {
            continue;
        };
        let scheme = uri.scheme();
        if scheme == "file" {
            continue;
        }
        let kind = match scheme {
            "mtp" | "gphoto2" => VolumeKind::PhoneMtp,
            "google-drive" | "dav" | "davs" => VolumeKind::CloudAccount,
            "smb" | "sftp" | "ftp" | "ftps" | "nfs" => VolumeKind::NetworkShare,
            _ => VolumeKind::Other,
        };
        let icon_name = IconExt::to_string(&mount.icon()).map(|g| g.to_string());
        out.push(VolumeInfo {
            id: format!("gio:{raw_uri}"),
            label: mount.name().to_string(),
            kind,
            icon_name,
            mount_uri: Some(uri),
            is_mounted: true,
            is_encrypted: false,
            is_locked: false,
            can_eject: mount.can_eject(),
            total_bytes: None,
            free_bytes: None,
        });
    }
    out
}
