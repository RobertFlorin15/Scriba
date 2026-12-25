//! Headless GVfs provider running all `!Send` GLib/GIO calls on a dedicated
//! `glib::MainContext` worker thread.

pub mod auth;
pub mod worker;

use scriba_core::{
    AuthRequest, BoxFuture, DirStream, ScribaUri, VfsEntry, VfsError, VfsProvider, WatchStream,
};

use crate::gvfs::worker::{GioCommand, spawn_glib_worker};

const GVFS_SCHEMES: &[&str] = &[
    "smb",
    "sftp",
    "dav",
    "davs",
    "mtp",
    "google-drive",
    "admin",
    "network",
    "ftp",
    "ftps",
    "recent",
    "computer",
];

/// `Send + Sync` facade over the dedicated GLib/GVfs worker thread.
#[derive(Clone)]
pub struct GvfsProvider {
    cmd_tx: async_channel::Sender<GioCommand>,
    auth_rx: async_channel::Receiver<AuthRequest>,
}

impl Default for GvfsProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GvfsProvider {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = async_channel::bounded(128);
        let (auth_tx, auth_rx) = async_channel::bounded(16);
        spawn_glib_worker(cmd_rx, auth_tx);
        Self { cmd_tx, auth_rx }
    }

    /// Returns a receiver for interactive `gio::MountOperation` auth prompts
    /// (SMB/SFTP passwords, Polkit elevation for `admin://`).
    pub fn subscribe_auth_requests(&self) -> async_channel::Receiver<AuthRequest> {
        self.auth_rx.clone()
    }
}

impl VfsProvider for GvfsProvider {
    fn supports_scheme(&self, scheme: &str) -> bool {
        GVFS_SCHEMES.contains(&scheme)
    }

    fn read_dir(&self, uri: &ScribaUri) -> DirStream {
        let (tx, rx) = async_channel::bounded(16);
        let _ = self.cmd_tx.try_send(GioCommand::ReadDir {
            uri: uri.clone(),
            tx,
        });
        rx
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::Stat { uri, reply: tx })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn create_dir(&self, uri: &ScribaUri, recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::CreateDir {
                    uri,
                    recursive,
                    reply: tx,
                })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn create_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::CreateFile { uri, reply: tx })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn rename(&self, from: &ScribaUri, to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let from = from.clone();
        let to = to.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::Rename {
                    from,
                    to,
                    reply: tx,
                })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::DeletePermanent { uri, reply: tx })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn watch(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::Watch { uri, reply: tx })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }

    fn read_preview(
        &self,
        uri: &ScribaUri,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>> {
        let cmd_tx = self.cmd_tx.clone();
        let uri = uri.clone();
        Box::pin(async move {
            let (tx, rx) = async_channel::bounded(1);
            cmd_tx
                .send(GioCommand::ReadPreview {
                    uri,
                    max_bytes,
                    reply: tx,
                })
                .await
                .map_err(|_| VfsError::Io("GLib worker stopped".into()))?;
            rx.recv()
                .await
                .map_err(|_| VfsError::Io("GLib worker dropped reply".into()))?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gvfs_worker_reads_local_file_uri() {
        smol::block_on(async {
            let tmp = tempfile::TempDir::new().unwrap();
            let f = tmp.path().join("gvfs_test.txt");
            std::fs::write(&f, b"hello gvfs").unwrap();

            let provider = GvfsProvider::new();
            assert!(provider.supports_scheme("smb"));
            assert!(provider.supports_scheme("sftp"));
            assert!(provider.supports_scheme("admin"));
            assert!(provider.supports_scheme("mtp"));
            assert!(provider.supports_scheme("google-drive"));

            let dir_uri = ScribaUri::from_local_path(tmp.path());
            let rx = provider.read_dir(&dir_uri);
            let mut entries = Vec::new();
            while let Ok(batch) = rx.recv().await {
                entries.extend(batch.unwrap());
            }
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].name, "gvfs_test.txt");

            let st = provider
                .stat(&ScribaUri::from_local_path(&f))
                .await
                .unwrap();
            assert_eq!(st.size, 10);
        });
    }
}
