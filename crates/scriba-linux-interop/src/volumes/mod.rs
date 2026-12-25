pub mod gio_volumes;
pub mod udisks2;

use scriba_core::{BoxFuture, InteropError, ScribaUri, VolumeEvent, VolumeInfo, VolumeManager};

/// Hybrid volume manager combining `org.freedesktop.UDisks2` (drives, partitions,
/// removable media, LUKS) with `gio::VolumeMonitor` (GVfs network, MTP, cloud).
#[derive(Clone)]
pub struct LinuxVolumeManager {
    events_rx: async_channel::Receiver<VolumeEvent>,
}

impl Default for LinuxVolumeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxVolumeManager {
    pub fn new() -> Self {
        let (tx, rx) = async_channel::bounded(64);
        udisks2::spawn_udisks2_watcher(tx);
        Self { events_rx: rx }
    }
}

impl VolumeManager for LinuxVolumeManager {
    fn list_volumes(&self) -> BoxFuture<'_, Result<Vec<VolumeInfo>, InteropError>> {
        Box::pin(async move {
            let mut vols = udisks2::list_udisks2_volumes().await.unwrap_or_default();
            let gio_vols = smol::unblock(gio_volumes::list_gio_mounts).await;
            vols.extend(gio_vols);
            Ok(vols)
        })
    }

    fn mount(&self, volume_id: &str) -> BoxFuture<'_, Result<ScribaUri, InteropError>> {
        let id = volume_id.to_string();
        Box::pin(async move {
            if let Some(obj_path) = id.strip_prefix("udisks2:") {
                udisks2::mount_udisks2(obj_path).await
            } else if let Some(uri) = id.strip_prefix("gio:") {
                ScribaUri::parse(uri).map_err(|e| InteropError::Other(e.to_string()))
            } else {
                Err(InteropError::NotFound(id))
            }
        })
    }

    fn unmount(&self, volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        let id = volume_id.to_string();
        Box::pin(async move {
            if let Some(obj_path) = id.strip_prefix("udisks2:") {
                udisks2::unmount_udisks2(obj_path).await
            } else {
                Err(InteropError::Unsupported(format!(
                    "unmount not implemented for {id}"
                )))
            }
        })
    }

    fn eject(&self, volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>> {
        let id = volume_id.to_string();
        Box::pin(async move {
            if let Some(obj_path) = id.strip_prefix("udisks2:") {
                udisks2::eject_udisks2(obj_path).await
            } else {
                Err(InteropError::Unsupported(format!(
                    "eject not implemented for {id}"
                )))
            }
        })
    }

    fn unlock_luks(
        &self,
        volume_id: &str,
        passphrase: &str,
    ) -> BoxFuture<'_, Result<(), InteropError>> {
        let id = volume_id.to_string();
        let pass = passphrase.to_string();
        Box::pin(async move {
            if let Some(obj_path) = id.strip_prefix("udisks2:") {
                udisks2::unlock_luks_udisks2(obj_path, &pass).await
            } else {
                Err(InteropError::Unsupported(format!(
                    "LUKS unlock not supported for {id}"
                )))
            }
        })
    }

    fn subscribe_events(&self) -> async_channel::Receiver<VolumeEvent> {
        self.events_rx.clone()
    }
}
