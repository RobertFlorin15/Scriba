use std::time::Duration;

use scriba_core::{FileManagerCommand, ScribaUri};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::RequestNameFlags;
use zbus::interface;

struct FileManager1Impl {
    tx: async_channel::Sender<FileManagerCommand>,
}

struct ScribaApplicationImpl {
    tx: async_channel::Sender<FileManagerCommand>,
}

#[interface(name = "io.github.scriba.Application")]
impl ScribaApplicationImpl {
    async fn open_locations(&self, uris: Vec<String>, startup_id: String, new_window: bool) {
        let parsed: Vec<ScribaUri> = uris.iter().filter_map(|u| ScribaUri::parse(u).ok()).collect();
        let _ = self
            .tx
            .send(FileManagerCommand::OpenLocations {
                uris: parsed,
                startup_id,
                new_window,
            })
            .await;
    }
}

/// Forwards launch arguments to an already-running Scriba instance over session D-Bus.
/// Returns `true` if the running instance accepted the call within 500 ms.
pub fn try_forward_to_running_instance(
    uris: &[ScribaUri],
    startup_id: &str,
    new_window: bool,
) -> bool {
    let uri_strings: Vec<String> = uris.iter().map(|u| u.as_str().to_string()).collect();
    let startup_id = startup_id.to_string();
    smol::block_on(async move {
        let call = async move {
            let conn = zbus::Connection::session().await.ok()?;
            conn.call_method(
                Some("io.github.scriba.Scriba"),
                "/io/github/scriba/Application",
                Some("io.github.scriba.Application"),
                "OpenLocations",
                &(uri_strings, startup_id, new_window),
            )
            .await
            .ok()?;
            Some(())
        };
        let timeout = async {
            smol::Timer::after(Duration::from_millis(500)).await;
            None
        };
        smol::future::or(call, timeout).await.is_some()
    })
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
                let svc = FileManager1Impl { tx: tx.clone() };
                let app_svc = ScribaApplicationImpl { tx };
                let conn_res = ConnectionBuilder::session()
                    .and_then(|b| b.serve_at("/org/freedesktop/FileManager1", svc))
                    .and_then(|b| b.serve_at("/io/github/scriba/Application", app_svc));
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

            let app_svc = ScribaApplicationImpl {
                tx: rx_sender_for_test(&svc),
            };
            app_svc
                .open_locations(vec!["file:///tmp".into()], "tok-4".into(), true)
                .await;
            match rx.recv().await.unwrap() {
                FileManagerCommand::OpenLocations {
                    uris,
                    startup_id,
                    new_window,
                } => {
                    assert_eq!(uris.len(), 1);
                    assert_eq!(uris[0].as_str(), "file:///tmp");
                    assert_eq!(startup_id, "tok-4");
                    assert!(new_window);
                }
                other => panic!("unexpected command: {other:?}"),
            }
        });
    }

    fn rx_sender_for_test(svc: &FileManager1Impl) -> async_channel::Sender<FileManagerCommand> {
        svc.tx.clone()
    }
}
