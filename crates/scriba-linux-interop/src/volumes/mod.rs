pub mod gio_volumes;
pub mod udisks2;

use std::sync::{Arc, Mutex};

use scriba_core::{BoxFuture, InteropError, ScribaUri, VolumeEvent, VolumeInfo, VolumeManager};

/// Hybrid volume manager combining `org.freedesktop.UDisks2` (drives, partitions,
/// removable media, LUKS) with `gio::VolumeMonitor` (GVfs network, MTP, cloud).
#[derive(Clone)]
pub struct LinuxVolumeManager {
    subscribers: Arc<Mutex<Vec<async_channel::Sender<VolumeEvent>>>>,
}

impl Default for LinuxVolumeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxVolumeManager {
    pub fn new() -> Self {
        let (raw_tx, raw_rx) = async_channel::bounded(64);
        let subscribers: Arc<Mutex<Vec<async_channel::Sender<VolumeEvent>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let subs_fanout = subscribers.clone();
        udisks2::spawn_udisks2_watcher(raw_tx);
        let _ = std::thread::Builder::new()
            .name("scriba-vol-fanout".into())
            .spawn(move || {
                while let Ok(ev) = raw_rx.recv_blocking() {
                    if let Ok(mut subs) = subs_fanout.lock() {
                        subs.retain(|s| !s.is_closed());
                        for tx in subs.iter() {
                            let _ = tx.try_send(ev.clone());
                        }
                    }
                }
            });
        Self { subscribers }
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
        let (tx, rx) = async_channel::bounded(64);
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.retain(|s| !s.is_closed());
            subs.push(tx);
        }
        rx
    }
}
