use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gio::prelude::*;
use scriba_core::{
    AuthRequest, DirChangeEvent, FileKind, ScribaUri, VfsEntry, VfsError,
};

use crate::gvfs::auth::create_mount_operation;

const STD_ATTRS: &str = "standard::name,standard::display-name,standard::type,standard::size,\
standard::is-hidden,standard::is-symlink,standard::content-type,standard::icon,\
standard::symlink-target,standard::target-uri,time::modified,time::access,time::created,\
access::can-read,access::can-write,unix::mode";

const FIRST_BATCH: usize = 128;
const NEXT_BATCH: usize = 512;

/// Commands dispatched from `Send + Sync` [`crate::gvfs::GvfsProvider`] into the
/// dedicated `scriba-glib-worker` thread.
pub enum GioCommand {
    ReadDir {
        uri: ScribaUri,
        tx: async_channel::Sender<Result<Vec<VfsEntry>, VfsError>>,
    },
    Stat {
        uri: ScribaUri,
        reply: async_channel::Sender<Result<VfsEntry, VfsError>>,
    },
    CreateDir {
        uri: ScribaUri,
        recursive: bool,
        reply: async_channel::Sender<Result<(), VfsError>>,
    },
    CreateFile {
        uri: ScribaUri,
        reply: async_channel::Sender<Result<(), VfsError>>,
    },
    Rename {
        from: ScribaUri,
        to: ScribaUri,
        reply: async_channel::Sender<Result<(), VfsError>>,
    },
    DeletePermanent {
        uri: ScribaUri,
        reply: async_channel::Sender<Result<(), VfsError>>,
    },
    Watch {
        uri: ScribaUri,
        reply: async_channel::Sender<Result<async_channel::Receiver<DirChangeEvent>, VfsError>>,
    },
    ReadPreview {
        uri: ScribaUri,
        max_bytes: usize,
        reply: async_channel::Sender<Result<Vec<u8>, VfsError>>,
    },
}

/// Spawns the dedicated GLib `MainContext` worker thread.
pub fn spawn_glib_worker(
    cmd_rx: async_channel::Receiver<GioCommand>,
    auth_tx: async_channel::Sender<AuthRequest>,
) {
    let _ = std::thread::Builder::new()
        .name("scriba-glib-worker".into())
        .spawn(move || {
            let main_context = glib::MainContext::new();
            let main_loop = glib::MainLoop::new(Some(&main_context), false);

            let ctx_for_tasks = main_context.clone();
            let loop_for_quit = main_loop.clone();

            main_context.spawn_local(async move {
                while let Ok(cmd) = cmd_rx.recv().await {
                    let ctx = ctx_for_tasks.clone();
                    let auth = auth_tx.clone();
                    ctx_for_tasks.spawn_local(async move {
                        handle_command(cmd, &ctx, auth).await;
                    });
                }
                loop_for_quit.quit();
            });

            let _ = main_context.with_thread_default(|| {
                main_loop.run();
            });
        });
}

async fn handle_command(
    cmd: GioCommand,
    ctx: &glib::MainContext,
    auth_tx: async_channel::Sender<AuthRequest>,
) {
    match cmd {
        GioCommand::ReadDir { uri, tx } => {
            stream_read_dir(uri, tx, ctx, auth_tx).await;
        }
        GioCommand::Stat { uri, reply } => {
            let file = gio::File::for_uri(uri.as_str());
            let res = file
                .query_info_future(STD_ATTRS, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
                .await
                .map(|info| info_to_entry(&file, &info))
                .map_err(map_glib_err);
            let _ = reply.try_send(res);
        }
        GioCommand::CreateDir {
            uri,
            recursive,
            reply,
        } => {
            let file = gio::File::for_uri(uri.as_str());
            let res = if recursive {
                file.make_directory_with_parents(gio::Cancellable::NONE)
                    .map_err(map_glib_err)
            } else {
                file.make_directory_future(glib::Priority::DEFAULT)
                    .await
                    .map_err(map_glib_err)
            };
            let _ = reply.try_send(res);
        }
        GioCommand::CreateFile { uri, reply } => {
            let file = gio::File::for_uri(uri.as_str());
            let res = file
                .create_future(
                    gio::FileCreateFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
                .map(|_| ())
                .map_err(map_glib_err);
            let _ = reply.try_send(res);
        }
        GioCommand::Rename { from, to, reply } => {
            let from_file = gio::File::for_uri(from.as_str());
            let to_name = to.file_name().unwrap_or_default();
            let res = from_file
                .set_display_name_future(&to_name, glib::Priority::DEFAULT)
                .await
                .map(|_| ())
                .map_err(map_glib_err);
            let _ = reply.try_send(res);
        }
        GioCommand::DeletePermanent { uri, reply } => {
            let file = gio::File::for_uri(uri.as_str());
            let res = file
                .delete_future(glib::Priority::DEFAULT)
                .await
                .map_err(map_glib_err);
            let _ = reply.try_send(res);
        }
        GioCommand::Watch { uri, reply } => {
            let file = gio::File::for_uri(uri.as_str());
            let monitor = match file.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
                Ok(m) => m,
                Err(err) => {
                    let _ = reply.try_send(Err(map_glib_err(err)));
                    return;
                }
            };
            let (tx, rx) = async_channel::bounded(64);
            let tx_check = tx.clone();
            let dir_uri = uri.clone();
            let _handler = monitor.connect_changed(move |_mon, changed, other, event| {
                let changed_uri = ScribaUri::parse(&changed.uri()).unwrap_or_else(|_| dir_uri.clone());
                let mapped = match event {
                    gio::FileMonitorEvent::Created => DirChangeEvent::Created(changed_uri),
                    gio::FileMonitorEvent::Deleted => DirChangeEvent::Deleted(changed_uri),
                    gio::FileMonitorEvent::Changed
                    | gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::AttributeChanged => DirChangeEvent::Modified(changed_uri),
                    gio::FileMonitorEvent::Renamed => {
                        let to = other
                            .and_then(|f| ScribaUri::parse(&f.uri()).ok())
                            .unwrap_or_else(|| changed_uri.clone());
                        DirChangeEvent::Renamed {
                            from: changed_uri,
                            to,
                        }
                    }
                    _ => DirChangeEvent::NeedsFullReload(dir_uri.clone()),
                };
                let _ = tx.try_send(mapped);
            });
            let _ = reply.try_send(Ok(rx));
            // Keep monitor alive while receiver exists, cancel immediately once dropped.
            let keep_alive = monitor;
            loop {
                glib::timeout_future(Duration::from_secs(2)).await;
                if keep_alive.is_cancelled() || tx_check.is_closed() {
                    keep_alive.cancel();
                    break;
                }
            }
        }
        GioCommand::ReadPreview {
            uri,
            max_bytes,
            reply,
        } => {
            let file = gio::File::for_uri(uri.as_str());
            let res = if let Some(local) = uri.to_local_path() {
                std::fs::File::open(local)
                    .and_then(|f| {
                        let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
                        f.take(max_bytes as u64).read_to_end(&mut buf)?;
                        Ok(buf)
                    })
                    .map_err(VfsError::from)
            } else {
                match file.read_future(glib::Priority::DEFAULT).await {
                    Ok(stream) => stream
                        .read_bytes_future(max_bytes, glib::Priority::DEFAULT)
                        .await
                        .map(|bytes| bytes.to_vec())
                        .map_err(map_glib_err),
                    Err(err) => Err(map_glib_err(err)),
                }
            };
            let _ = reply.try_send(res);
        }
    }
}

async fn stream_read_dir(
    uri: ScribaUri,
    tx: async_channel::Sender<Result<Vec<VfsEntry>, VfsError>>,
    ctx: &glib::MainContext,
    auth_tx: async_channel::Sender<AuthRequest>,
) {
    let file = gio::File::for_uri(uri.as_str());
    let enumerator = match file
        .enumerate_children_future(
            STD_ATTRS,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
    {
        Ok(e) => e,
        Err(err) if err.matches(gio::IOErrorEnum::NotMounted) => {
            let mount_op = create_mount_operation(ctx, auth_tx);
            if let Err(mount_err) = file
                .mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&mount_op))
                .await
            {
                let _ = tx.try_send(Err(map_glib_err(mount_err)));
                return;
            }
            match file
                .enumerate_children_future(
                    STD_ATTRS,
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
            {
                Ok(e) => e,
                Err(e2) => {
                    let _ = tx.try_send(Err(map_glib_err(e2)));
                    return;
                }
            }
        }
        Err(err) => {
            let _ = tx.try_send(Err(map_glib_err(err)));
            return;
        }
    };

    let mut batch_size = FIRST_BATCH as i32;
    loop {
        if tx.is_closed() {
            let _ = enumerator.close(gio::Cancellable::NONE);
            return;
        }
        match enumerator
            .next_files_future(batch_size, glib::Priority::DEFAULT)
            .await
        {
            Ok(infos) if infos.is_empty() => break,
            Ok(infos) => {
                let mut entries = Vec::with_capacity(infos.len());
                for info in infos {
                    let child = enumerator.child(&info);
                    entries.push(info_to_entry(&child, &info));
                }
                if tx.send(Ok(entries)).await.is_err() {
                    let _ = enumerator.close(gio::Cancellable::NONE);
                    return;
                }
                batch_size = NEXT_BATCH as i32;
            }
            Err(err) => {
                let _ = tx.try_send(Err(map_glib_err(err)));
                return;
            }
        }
    }
}

fn info_to_entry(file: &gio::File, info: &gio::FileInfo) -> VfsEntry {
    let raw_name = info.name().to_string_lossy().into_owned();
    let display_name_str = info.display_name().to_string();
    let display_name = (!display_name_str.is_empty()).then_some(display_name_str.clone());
    let raw_uri = file.uri().to_string();
    let is_virtual_listing =
        raw_uri.starts_with("recent://") || raw_uri.starts_with("network://");
    let target_uri = info
        .has_attribute("standard::target-uri")
        .then(|| info.attribute_string("standard::target-uri"))
        .flatten()
        .map(|g| g.to_string())
        .filter(|s| !s.is_empty())
        .and_then(|s| ScribaUri::parse(&s).ok());
    let uri = target_uri
        .or_else(|| ScribaUri::parse(&raw_uri).ok())
        .unwrap_or_else(|| ScribaUri::parse("file:///").unwrap());
    let name = if is_virtual_listing && !display_name_str.is_empty() {
        display_name_str
    } else {
        raw_name.clone()
    };
    let is_symlink = info.has_attribute("standard::is-symlink") && info.is_symlink();

    let kind = if is_symlink {
        FileKind::Symlink {
            target_is_dir: info.file_type() == gio::FileType::Directory,
            broken: false,
        }
    } else {
        match info.file_type() {
            gio::FileType::Directory => FileKind::Directory,
            gio::FileType::Regular => FileKind::File,
            gio::FileType::Mountable | gio::FileType::Shortcut => FileKind::MountPoint,
            gio::FileType::Special => FileKind::Other,
            _ => FileKind::Other,
        }
    };

    let modified = info
        .has_attribute("time::modified")
        .then(|| info.modification_time());
    let accessed = info
        .attribute_uint64("time::access")
        .checked_mul(1)
        .filter(|&s| s > 0)
        .map(|s| UNIX_EPOCH + Duration::from_secs(s));
    let created: Option<SystemTime> = info
        .attribute_uint64("time::created")
        .checked_mul(1)
        .filter(|&s| s > 0)
        .map(|s| UNIX_EPOCH + Duration::from_secs(s));

    let mode = info
        .has_attribute("unix::mode")
        .then(|| info.attribute_uint32("unix::mode"));
    let symlink_target = info
        .has_attribute("standard::symlink-target")
        .then(|| info.symlink_target())
        .flatten()
        .map(|p| p.to_string_lossy().into_owned());
    let mime_type = info.content_type().map(|g| g.to_string());
    let icon_name = info
        .icon()
        .and_then(|ic| IconExt::to_string(&ic))
        .map(|g| g.to_string());
    let is_readable = if info.has_attribute("access::can-read") {
        info.boolean("access::can-read")
    } else {
        true
    };

    VfsEntry {
        uri,
        name,
        display_name,
        kind,
        size: if kind == FileKind::Directory {
            0
        } else {
            info.size().max(0) as u64
        },
        modified,
        accessed,
        created,
        mime_type,
        icon_name,
        is_hidden: info.is_hidden() || raw_name.starts_with('.'),
        is_readable,
        is_writable: info.boolean("access::can-write"),
        unix_mode: mode,
        symlink_target,
        trash_orig_path: None,
        trash_deleted_at: None,
    }
}

fn map_glib_err(err: glib::Error) -> VfsError {
    if err.matches(gio::IOErrorEnum::NotFound) {
        VfsError::NotFound(err.to_string())
    } else if err.matches(gio::IOErrorEnum::PermissionDenied) {
        VfsError::PermissionDenied(err.to_string())
    } else if err.matches(gio::IOErrorEnum::Exists) {
        VfsError::AlreadyExists(err.to_string())
    } else if err.matches(gio::IOErrorEnum::Cancelled) {
        VfsError::Cancelled
    } else {
        VfsError::Io(err.to_string())
    }
}
