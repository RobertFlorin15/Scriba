use std::time::Duration;

use scriba_core::{FileManagerCommand, ScribaUri};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::RequestNameFlags;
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
            .send(FileManagerCommand::ShowFolders {
                uris: parsed,
                startup_id,
            })
            .await;
    }

    async fn show_items(&self, uris: Vec<String>, startup_id: String) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .send(FileManagerCommand::ShowItems {
                uris: parsed,
                startup_id,
            })
            .await;
    }

    async fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .send(FileManagerCommand::ShowItemProperties {
                uris: parsed,
                startup_id,
            })
            .await;
    }
}

/// Starts the session D-Bus service for `io.github.scriba.Scriba` and attempts
/// to claim `org.freedesktop.FileManager1` without stealing ownership from an
/// already-running Scriba instance.
pub fn start_file_manager1_service() -> async_channel::Receiver<FileManagerCommand> {
    let (tx, rx) = async_channel::bounded(16);
    let tx_watch = tx.clone();
    let _ = std::thread::Builder::new()
        .name("scriba-dbus-fm1".into())
        .spawn(move || {
            smol::block_on(async move {
                let svc = FileManager1Impl { tx };
                let conn_res = ConnectionBuilder::session()
                    .and_then(|b| b.serve_at("/org/freedesktop/FileManager1", svc));
                let Ok(builder) = conn_res else {
                    return;
                };
                match builder.build().await {
                    Ok(conn) => {
                        let flags = RequestNameFlags::DoNotQueue.into();
                        if let Err(err) = conn
                            .request_name_with_flags("io.github.scriba.Scriba", flags)
                            .await
                        {
                            tracing::debug!(
                                error = %err,
                                "io.github.scriba.Scriba already owned by another instance"
                            );
                        }
                        if let Err(err) = conn
                            .request_name_with_flags("org.freedesktop.FileManager1", flags)
                            .await
                        {
                            tracing::debug!(
                                error = %err,
                                "org.freedesktop.FileManager1 already owned; skipping claim"
                            );
                        }
                        // Keep connection alive only while a receiver exists.
                        while !tx_watch.is_closed() {
                            smol::Timer::after(Duration::from_secs(2)).await;
                        }
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "session D-Bus unavailable");
                    }
                }
            });
        });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_manager1_emits_show_folders_items_and_properties() {
        smol::block_on(async {
            let (tx, rx) = async_channel::bounded(8);
            let svc = FileManager1Impl { tx };

            svc.show_folders(vec!["file:///tmp".into()], "tok-1".into())
                .await;
            match rx.recv().await.unwrap() {
                FileManagerCommand::ShowFolders { uris, startup_id } => {
                    assert_eq!(uris.len(), 1);
                    assert_eq!(uris[0].as_str(), "file:///tmp");
                    assert_eq!(startup_id, "tok-1");
                }
                other => panic!("unexpected command: {other:?}"),
            }

            svc.show_items(vec!["file:///tmp/demo.txt".into()], "tok-2".into())
                .await;
            match rx.recv().await.unwrap() {
                FileManagerCommand::ShowItems { uris, startup_id } => {
                    assert_eq!(uris[0].file_name().as_deref(), Some("demo.txt"));
                    assert_eq!(startup_id, "tok-2");
                }
                other => panic!("unexpected command: {other:?}"),
            }

            svc.show_item_properties(vec!["file:///tmp/demo.txt".into()], "tok-3".into())
                .await;
            match rx.recv().await.unwrap() {
                FileManagerCommand::ShowItemProperties { uris, startup_id } => {
                    assert_eq!(uris[0].file_name().as_deref(), Some("demo.txt"));
                    assert_eq!(startup_id, "tok-3");
                }
                other => panic!("unexpected command: {other:?}"),
            }
        });
    }
}
