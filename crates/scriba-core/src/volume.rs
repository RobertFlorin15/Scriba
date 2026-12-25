use crate::{BoxFuture, InteropError, ScribaUri};

/// Kind of drive, partition, or virtual mount shown in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeKind {
    InternalPartition,
    RemovableDrive,
    OpticalDrive,
    NetworkShare,
    PhoneMtp,
    CloudAccount,
    EncryptedLuks,
    Other,
}

/// Descriptor for a mountable or mounted volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeInfo {
    pub id: String,
    pub label: String,
    pub kind: VolumeKind,
    pub icon_name: Option<String>,
    pub mount_uri: Option<ScribaUri>,
    pub is_mounted: bool,
    pub is_encrypted: bool,
    pub is_locked: bool,
    pub can_eject: bool,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

/// Live events emitted when drives are attached, mounted, unmounted, or removed.
#[derive(Clone, Debug)]
pub enum VolumeEvent {
    Added(VolumeInfo),
    Changed(VolumeInfo),
    Removed(String),
}

/// Real-time drive, partition, LUKS, and GVfs volume manager abstraction.
pub trait VolumeManager: Send + Sync {
    fn list_volumes(&self) -> BoxFuture<'_, Result<Vec<VolumeInfo>, InteropError>>;
    fn mount(&self, volume_id: &str) -> BoxFuture<'_, Result<ScribaUri, InteropError>>;
    fn unmount(&self, volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>>;
    fn eject(&self, volume_id: &str) -> BoxFuture<'_, Result<(), InteropError>>;
    fn unlock_luks(
        &self,
        volume_id: &str,
        passphrase: &str,
    ) -> BoxFuture<'_, Result<(), InteropError>>;
    fn subscribe_events(&self) -> async_channel::Receiver<VolumeEvent>;
}
