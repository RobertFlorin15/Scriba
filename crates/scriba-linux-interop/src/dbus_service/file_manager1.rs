use scriba_core::{FileManagerCommand, ScribaUri};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::interface;

struct FileManager1Impl {
    tx: async_channel::Sender<FileManagerCommand>,
}

#[interface(name = "org.freedesktop.FileManager1")]
impl FileManager1Impl {
    async fn show_folders(&self, uris: Vec<String>, startup_id: String) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .try_send(FileManagerCommand::ShowFolders {
                uris: parsed,
                startup_id,
            });
    }

    async fn show_items(&self, uris: Vec<String>, startup_id: String) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .try_send(FileManagerCommand::ShowItems {
                uris: parsed,
                startup_id,
            });
    }

    async fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .try_send(FileManagerCommand::ShowItemProperties {
                uris: parsed,
                startup_id,
            });
    }
}

/// Starts the session D-Bus service for `io.github.scriba.Scriba` and attempts
/// to claim `org.freedesktop.FileManager1` so external apps can invoke "Show in Folder".
pub fn start_file_manager1_service() -> async_channel::Receiver<FileManagerCommand> {
    let (tx, rx) = async_channel::bounded(16);
    let _ = std::thread::Builder::new()
        .name("scriba-dbus-fm1".into())
        .spawn(move || {
            smol::block_on(async move {
                let svc = FileManager1Impl { tx };
                let conn_res = ConnectionBuilder::session()
                    .and_then(|b| b.name("io.github.scriba.Scriba"))
                    .and_then(|b| b.serve_at("/org/freedesktop/FileManager1", svc));
                let Ok(builder) = conn_res else {
                    return;
                };
                match builder.build().await {
                    Ok(conn) => {
                        if let Err(err) = conn.request_name("org.freedesktop.FileManager1").await {
                            tracing::debug!(
                                error = %err,
                                "org.freedesktop.FileManager1 already owned; serving io.github.scriba.Scriba"
                            );
                        }
                        // Keep connection alive for the lifetime of the app.
                        std::future::pending::<()>().await;
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "session D-Bus unavailable");
                    }
                }
            });
        });
    rx
}
