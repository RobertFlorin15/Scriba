pub mod transfer;

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gio::prelude::*;
use scriba_core::{
    ConflictRequest, ConflictResolution, DesktopInterop, FileOperation, FileOperationQueue, OpId,
    OpProgress, OpState, ScribaUri, VfsError, VfsProvider,
};

use crate::ops_queue::transfer::{
    OpControl, compress_sources, copy_file_fast, extract_archive, measure_sources,
    sync_destination_fs, unique_copy_destination,
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(50);

/// Broadcasts operation progress events to every open workspace window.
#[derive(Clone)]
struct ProgressBroadcaster(Arc<Mutex<Vec<async_channel::Sender<OpProgress>>>>);

impl ProgressBroadcaster {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Vec::new())))
    }

    fn subscribe(&self) -> async_channel::Receiver<OpProgress> {
        let (tx, rx) = async_channel::bounded(256);
        if let Ok(mut subs) = self.0.lock() {
            subs.retain(|s| !s.is_closed());
            subs.push(tx);
        }
        rx
    }

    fn try_send(&self, prog: OpProgress) {
        if let Ok(mut subs) = self.0.lock() {
            subs.retain(|s| !s.is_closed());
            for tx in subs.iter() {
                let _ = tx.try_send(prog.clone());
            }
        }
    }

    /// Delivers terminal states (`Completed`, `Cancelled`, `Failed`) reliably,
    /// evicting one queued non-terminal update if a subscriber's channel is full.
    fn send_terminal(&self, prog: OpProgress) {
        let subs: Vec<async_channel::Sender<OpProgress>> = self
            .0
            .lock()
            .map(|mut s| {
                s.retain(|tx| !tx.is_closed());
                s.clone()
            })
            .unwrap_or_default();
        for tx in subs {
            if let Err(async_channel::TrySendError::Full(p)) = tx.try_send(prog.clone()) {
                let _ = tx.send_blocking(p);
            }
        }
    }
}

/// Bounded worker-pool implementation of [`FileOperationQueue`].
#[derive(Clone)]
pub struct OpQueueEngine {
    next_id: Arc<AtomicU64>,
    controls: Arc<Mutex<HashMap<OpId, Arc<OpControl>>>>,
    interop: Arc<dyn DesktopInterop>,
    vfs: Option<Arc<dyn VfsProvider>>,
    progress_tx: ProgressBroadcaster,
    conflict_tx: async_channel::Sender<ConflictRequest>,
    conflict_rx: async_channel::Receiver<ConflictRequest>,
}

impl OpQueueEngine {
    pub fn new(interop: Arc<dyn DesktopInterop>) -> Self {
        let (conflict_tx, conflict_rx) = async_channel::bounded(16);
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            controls: Arc::new(Mutex::new(HashMap::new())),
            interop,
            vfs: None,
            progress_tx: ProgressBroadcaster::new(),
            conflict_tx,
            conflict_rx,
        }
    }

    pub fn with_vfs(interop: Arc<dyn DesktopInterop>, vfs: Arc<dyn VfsProvider>) -> Self {
        let (conflict_tx, conflict_rx) = async_channel::bounded(16);
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            controls: Arc::new(Mutex::new(HashMap::new())),
            interop,
            vfs: Some(vfs),
            progress_tx: ProgressBroadcaster::new(),
            conflict_tx,
            conflict_rx,
        }
    }
}

impl FileOperationQueue for OpQueueEngine {
    fn enqueue(&self, op: FileOperation) -> OpId {
        let op_id = OpId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let control = Arc::new(OpControl::new());
        if let Ok(mut map) = self.controls.lock() {
            map.insert(op_id, control.clone());
        }

        let label = operation_label(&op);
        self.progress_tx.try_send(OpProgress {
            op_id,
            label: label.clone(),
            state: OpState::Queued,
            bytes_done: 0,
            bytes_total: None,
            items_done: 0,
            items_total: None,
            current_item: None,
            bytes_per_sec: 0,
            result_uri: None,
        });

        let controls = self.controls.clone();
        let interop = self.interop.clone();
        let vfs = self.vfs.clone();
        let progress_tx = self.progress_tx.clone();
        let conflict_tx = self.conflict_tx.clone();

        let _ = std::thread::Builder::new()
            .name(format!("scriba-op-{}", op_id.0))
            .spawn(move || {
                let outcome = execute_op(
                    op_id,
                    op,
                    &label,
                    &control,
                    &interop,
                    vfs.as_ref(),
                    &progress_tx,
                    &conflict_tx,
                );
                let (final_state, result_uri) = match outcome {
                    Ok(uri) => (OpState::Completed, uri),
                    Err(VfsError::Cancelled) => (OpState::Cancelled, None),
                    Err(err) => (OpState::Failed(err.to_string()), None),
                };
                progress_tx.send_terminal(OpProgress {
                    op_id,
                    label,
                    state: final_state,
                    bytes_done: 0,
                    bytes_total: None,
                    items_done: 0,
                    items_total: None,
                    current_item: None,
                    bytes_per_sec: 0,
                    result_uri,
                });
                if let Ok(mut map) = controls.lock() {
                    map.remove(&op_id);
                }
            });

        op_id
    }

    fn pause(&self, id: OpId) {
        if let Ok(map) = self.controls.lock()
            && let Some(ctrl) = map.get(&id)
        {
            ctrl.set_paused(true);
        }
    }

    fn resume(&self, id: OpId) {
        if let Ok(map) = self.controls.lock()
            && let Some(ctrl) = map.get(&id)
        {
            ctrl.set_paused(false);
        }
    }

    fn cancel(&self, id: OpId) {
        if let Ok(map) = self.controls.lock()
            && let Some(ctrl) = map.get(&id)
        {
            ctrl.cancel();
        }
    }

    fn subscribe_progress(&self) -> async_channel::Receiver<OpProgress> {
        self.progress_tx.subscribe()
    }

    fn subscribe_conflicts(&self) -> async_channel::Receiver<ConflictRequest> {
        self.conflict_rx.clone()
    }
}

fn operation_label(op: &FileOperation) -> String {
    match op {
        FileOperation::Copy { sources, .. } => format!("Copy {} item(s)", sources.len()),
        FileOperation::Move { sources, .. } => format!("Move {} item(s)", sources.len()),
        FileOperation::Trash { targets } => format!("Trash {} item(s)", targets.len()),
        FileOperation::RestoreFromTrash { targets } => {
            format!("Restore {} item(s)", targets.len())
        }
        FileOperation::EmptyTrash => "Empty Trash".into(),
        FileOperation::DeletePermanent { targets } => format!("Delete {} item(s)", targets.len()),
        FileOperation::ExtractArchive { archive, .. } => {
            format!("Extract {}", archive.file_name().unwrap_or_default())
        }
        FileOperation::Compress {
            sources, format, ..
        } => {
            format!("Compress {} item(s) ({})", sources.len(), format.label())
        }
    }
}

struct ConflictState {
    apply_all: Option<ConflictResolution>,
}

fn resolve_conflict(
    op_id: OpId,
    src: &Path,
    dst: &Path,
    state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    label: &str,
) -> Result<ConflictResolution, VfsError> {
    let source_size = fs::symlink_metadata(src).map(|m| m.len()).unwrap_or(0);
    let dest_size = fs::symlink_metadata(dst).map(|m| m.len()).unwrap_or(0);
    resolve_uri_conflict(
        op_id,
        ScribaUri::from_local_path(src),
        ScribaUri::from_local_path(dst),
        source_size,
        dest_size,
        state,
        conflict_tx,
        progress_tx,
        label,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_uri_conflict(
    op_id: OpId,
    source: ScribaUri,
    destination: ScribaUri,
    source_size: u64,
    dest_size: u64,
    state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    label: &str,
) -> Result<ConflictResolution, VfsError> {
    if let Some(cached) = &state.apply_all {
        return Ok(cached.clone());
    }

    let (reply_tx, reply_rx) = async_channel::bounded(1);

    progress_tx.try_send(OpProgress {
        op_id,
        label: label.to_string(),
        state: OpState::WaitingForConflict,
        bytes_done: 0,
        bytes_total: None,
        items_done: 0,
        items_total: None,
        current_item: Some(destination.display_path()),
        bytes_per_sec: 0,
        result_uri: None,
    });

    let req = ConflictRequest {
        op_id,
        source,
        destination,
        source_size,
        dest_size,
        reply: reply_tx,
    };

    if conflict_tx.send_blocking(req).is_err() {
        return Ok(ConflictResolution::Skip);
    }

    let Ok((choice, apply_all)) = reply_rx.recv_blocking() else {
        return Ok(ConflictResolution::CancelAll);
    };
    if apply_all && !matches!(choice, ConflictResolution::Rename(_)) {
        state.apply_all = Some(choice.clone());
    }
    Ok(choice)
}

fn is_descendant_or_same(src: &Path, dest_dir: &Path) -> bool {
    let src_canon = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let dst_canon = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    dst_canon == src_canon || dst_canon.starts_with(&src_canon)
}

fn is_same_device(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev(),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_op(
    op_id: OpId,
    op: FileOperation,
    label: &str,
    control: &OpControl,
    interop: &Arc<dyn DesktopInterop>,
    vfs: Option<&Arc<dyn VfsProvider>>,
    progress_tx: &ProgressBroadcaster,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
) -> Result<Option<ScribaUri>, VfsError> {
    let start = Instant::now();
    let mut last_emit = start - PROGRESS_THROTTLE;

    match op {
        FileOperation::Copy {
            sources,
            destination_dir,
        } => {
            let all_local = destination_dir.is_local_file()
                && sources.iter().all(ScribaUri::is_local_file);
            if !all_local {
                let mut conflict_state = ConflictState { apply_all: None };
                gio_copy_sources(
                    op_id,
                    label,
                    &sources,
                    &destination_dir,
                    control,
                    &mut conflict_state,
                    conflict_tx,
                    progress_tx,
                    start,
                    &mut last_emit,
                )?;
                return Ok(None);
            }

            let dest_dir = destination_dir
                .to_local_path()
                .ok_or_else(|| VfsError::UnsupportedScheme(destination_dir.scheme().into()))?;
            let src_paths: Vec<PathBuf> = sources
                .iter()
                .filter_map(ScribaUri::to_local_path)
                .collect();
            let (bytes_total, items_total) = measure_sources(&src_paths);
            let mut bytes_done = 0u64;
            let mut items_done = 0usize;
            let mut conflict_state = ConflictState { apply_all: None };
            let mut touched_cross_device = false;

            for src in &src_paths {
                control.check_pause_or_cancel()?;
                let Some(name) = src.file_name() else {
                    continue;
                };
                let src_meta = fs::symlink_metadata(src)?;
                let is_dir = src_meta.file_type().is_dir();
                if is_dir && is_descendant_or_same(src, &dest_dir) {
                    return Err(VfsError::Other(format!(
                        "Cannot copy folder '{}' into itself.",
                        name.to_string_lossy()
                    )));
                }
                if !is_same_device(src, &dest_dir) {
                    touched_cross_device = true;
                }

                let same_dir = src.parent() == Some(dest_dir.as_path());
                let (target, skip_existing_check) = if same_dir {
                    (
                        unique_copy_destination(&dest_dir, &name.to_string_lossy(), is_dir),
                        true,
                    )
                } else {
                    (dest_dir.join(name), false)
                };
                copy_entry_recursive(
                    op_id,
                    label,
                    src,
                    &target,
                    control,
                    &mut conflict_state,
                    conflict_tx,
                    progress_tx,
                    &mut bytes_done,
                    bytes_total,
                    &mut items_done,
                    items_total,
                    start,
                    &mut last_emit,
                    skip_existing_check,
                )?;
            }
            if touched_cross_device {
                sync_destination_fs(&dest_dir);
            }
            Ok(None)
        }
        FileOperation::Move {
            sources,
            destination_dir,
        } => {
            let all_local = destination_dir.is_local_file()
                && sources.iter().all(ScribaUri::is_local_file);
            if !all_local {
                let mut conflict_state = ConflictState { apply_all: None };
                gio_move_sources(
                    op_id,
                    label,
                    &sources,
                    &destination_dir,
                    control,
                    &mut conflict_state,
                    conflict_tx,
                    progress_tx,
                    start,
                    &mut last_emit,
                )?;
                return Ok(None);
            }

            let dest_dir = destination_dir
                .to_local_path()
                .ok_or_else(|| VfsError::UnsupportedScheme(destination_dir.scheme().into()))?;
            let src_paths: Vec<PathBuf> = sources
                .iter()
                .filter_map(ScribaUri::to_local_path)
                .collect();
            let (bytes_total, items_total) = measure_sources(&src_paths);
            let mut bytes_done = 0u64;
            let mut items_done = 0usize;
            let mut conflict_state = ConflictState { apply_all: None };

            for src in &src_paths {
                control.check_pause_or_cancel()?;
                let Some(name) = src.file_name() else {
                    continue;
                };
                let src_meta = fs::symlink_metadata(src)?;
                let is_dir = src_meta.file_type().is_dir();
                if is_dir && is_descendant_or_same(src, &dest_dir) {
                    return Err(VfsError::Other(format!(
                        "Cannot move folder '{}' into itself.",
                        name.to_string_lossy()
                    )));
                }
                let mut target = dest_dir.join(name);
                if src == &target {
                    continue;
                }
                if target.exists() || fs::symlink_metadata(&target).is_ok() {
                    match resolve_conflict(
                        op_id,
                        src,
                        &target,
                        &mut conflict_state,
                        conflict_tx,
                        progress_tx,
                        label,
                    )? {
                        ConflictResolution::Overwrite => {
                            remove_any(&target)?;
                        }
                        ConflictResolution::Skip => {
                            items_done += 1;
                            continue;
                        }
                        ConflictResolution::Rename(new_name) => {
                            let candidate = dest_dir.join(&new_name);
                            target = if candidate.exists() || fs::symlink_metadata(&candidate).is_ok()
                            {
                                unique_copy_destination(&dest_dir, &new_name, is_dir)
                            } else {
                                candidate
                            };
                        }
                        ConflictResolution::CancelAll => return Err(VfsError::Cancelled),
                    }
                }
                if fs::rename(src, &target).is_err() {
                    copy_entry_recursive(
                        op_id,
                        label,
                        src,
                        &target,
                        control,
                        &mut conflict_state,
                        conflict_tx,
                        progress_tx,
                        &mut bytes_done,
                        bytes_total,
                        &mut items_done,
                        items_total,
                        start,
                        &mut last_emit,
                        true,
                    )?;
                    // Flush destination filesystem before removing the source on cross-device move.
                    sync_destination_fs(&dest_dir);
                    remove_any(src)?;
                } else {
                    items_done += 1;
                }
            }
            Ok(None)
        }
        FileOperation::Trash { targets } => smol::block_on(interop.trash_files(&targets))
            .map(|()| None)
            .map_err(|e| VfsError::Io(e.to_string())),
        FileOperation::RestoreFromTrash { targets } => {
            smol::block_on(interop.restore_trashed(&targets))
                .map(|()| None)
                .map_err(|e| VfsError::Io(e.to_string()))
        }
        FileOperation::EmptyTrash => smol::block_on(interop.empty_trash())
            .map(|()| None)
            .map_err(|e| VfsError::Io(e.to_string())),
        FileOperation::DeletePermanent { targets } => {
            for uri in targets {
                control.check_pause_or_cancel()?;
                if let Some(path) = uri.to_local_path() {
                    remove_any(&path)?;
                } else if let Some(provider) = vfs {
                    smol::block_on(provider.delete_permanent(&uri))?;
                } else {
                    let gfile = gio::File::for_uri(uri.as_str());
                    gfile
                        .delete(None::<&gio::Cancellable>)
                        .map_err(|e| VfsError::Io(format!("delete failed for {uri}: {e}")))?;
                }
            }
            Ok(None)
        }
        FileOperation::ExtractArchive {
            archive,
            destination_dir,
        } => {
            let archive_path = archive
                .to_local_path()
                .ok_or_else(|| VfsError::UnsupportedScheme(archive.scheme().into()))?;
            let dest_dir = destination_dir
                .to_local_path()
                .ok_or_else(|| VfsError::UnsupportedScheme(destination_dir.scheme().into()))?;
            let mut items_done = 0usize;
            let mut bytes_done = 0u64;
            extract_archive(&archive_path, &dest_dir, control, |name, n| {
                items_done += 1;
                bytes_done += n;
                let now = Instant::now();
                if now.duration_since(last_emit) >= PROGRESS_THROTTLE {
                    last_emit = now;
                    let secs = now.duration_since(start).as_secs_f64().max(0.001);
                    progress_tx.try_send(OpProgress {
                        op_id,
                        label: label.to_string(),
                        state: OpState::Running,
                        bytes_done,
                        bytes_total: None,
                        items_done,
                        items_total: None,
                        current_item: Some(name.to_string()),
                        bytes_per_sec: (bytes_done as f64 / secs) as u64,
                        result_uri: None,
                    });
                }
            })
            .map(|out| Some(ScribaUri::from_local_path(&out)))
        }
        FileOperation::Compress {
            sources,
            archive_path,
            format,
        } => {
            let src_paths: Vec<PathBuf> = sources
                .iter()
                .filter_map(ScribaUri::to_local_path)
                .collect();
            let dst_path = archive_path
                .to_local_path()
                .ok_or_else(|| VfsError::UnsupportedScheme(archive_path.scheme().into()))?;
            let (bytes_total, items_total) = measure_sources(&src_paths);
            compress_sources(&src_paths, &dst_path, format, control, |name, bytes_done, items_done| {
                let now = Instant::now();
                if now.duration_since(last_emit) >= PROGRESS_THROTTLE {
                    last_emit = now;
                    let secs = now.duration_since(start).as_secs_f64().max(0.001);
                    progress_tx.try_send(OpProgress {
                        op_id,
                        label: label.to_string(),
                        state: OpState::Running,
                        bytes_done,
                        bytes_total: Some(bytes_total),
                        items_done,
                        items_total: Some(items_total),
                        current_item: Some(name.to_string()),
                        bytes_per_sec: (bytes_done as f64 / secs) as u64,
                        result_uri: None,
                    });
                }
            })
            .map(|out| Some(ScribaUri::from_local_path(&out)))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn gio_copy_sources(
    op_id: OpId,
    label: &str,
    sources: &[ScribaUri],
    destination_dir: &ScribaUri,
    control: &OpControl,
    conflict_state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    start: Instant,
    last_emit: &mut Instant,
) -> Result<(), VfsError> {
    let dest_root = gio::File::for_uri(destination_dir.as_str());
    let mut bytes_done = 0u64;
    let mut items_done = 0usize;

    for src_uri in sources {
        control.check_pause_or_cancel()?;
        let src_file = gio::File::for_uri(src_uri.as_str());
        let name = src_uri
            .file_name()
            .filter(|n| !n.is_empty())
            .or_else(|| src_file.basename().map(|b| b.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "item".into());
        let dst_uri = destination_dir.join(&name);
        let dst_file = dest_root.child(&name);
        gio_copy_entry_recursive(
            op_id,
            label,
            &src_file,
            src_uri,
            &dst_file,
            &dst_uri,
            control,
            conflict_state,
            conflict_tx,
            progress_tx,
            &mut bytes_done,
            &mut items_done,
            start,
            last_emit,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn gio_copy_entry_recursive(
    op_id: OpId,
    label: &str,
    src_file: &gio::File,
    src_uri: &ScribaUri,
    dst_file: &gio::File,
    dst_uri: &ScribaUri,
    control: &OpControl,
    conflict_state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    bytes_done: &mut u64,
    items_done: &mut usize,
    start: Instant,
    last_emit: &mut Instant,
) -> Result<(), VfsError> {
    control.check_pause_or_cancel()?;
    let info = src_file
        .query_info(
            "standard::type,standard::size,standard::name",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            None::<&gio::Cancellable>,
        )
        .map_err(|e| VfsError::Io(format!("stat failed for {src_uri}: {e}")))?;

    if info.file_type() == gio::FileType::Directory {
        if let Err(err) = dst_file.make_directory_with_parents(None::<&gio::Cancellable>)
            && !err.matches(gio::IOErrorEnum::Exists)
        {
            return Err(VfsError::Io(format!(
                "mkdir failed for {dst_uri}: {err}"
            )));
        }
        *items_done += 1;

        let enumerator = src_file
            .enumerate_children(
                "standard::name,standard::type,standard::size",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                None::<&gio::Cancellable>,
            )
            .map_err(|e| VfsError::Io(format!("enumerate failed for {src_uri}: {e}")))?;

        while let Some(child_info) = enumerator
            .next_file(None::<&gio::Cancellable>)
            .map_err(|e| VfsError::Io(format!("read dir failed for {src_uri}: {e}")))?
        {
            let child_name = child_info.name().to_string_lossy().into_owned();
            let child_src_file = src_file.child(&child_name);
            let child_src_uri = src_uri.join(&child_name);
            let child_dst_file = dst_file.child(&child_name);
            let child_dst_uri = dst_uri.join(&child_name);
            gio_copy_entry_recursive(
                op_id,
                label,
                &child_src_file,
                &child_src_uri,
                &child_dst_file,
                &child_dst_uri,
                control,
                conflict_state,
                conflict_tx,
                progress_tx,
                bytes_done,
                items_done,
                start,
                last_emit,
            )?;
        }
        return Ok(());
    }

    let mut actual_dst_file = dst_file.clone();
    let mut actual_dst_uri = dst_uri.clone();
    let mut overwrite = false;
    let src_size = info.size().max(0) as u64;

    if let Ok(dst_info) = actual_dst_file.query_info(
        "standard::size",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        None::<&gio::Cancellable>,
    ) {
        let dst_size = dst_info.size().max(0) as u64;
        match resolve_uri_conflict(
            op_id,
            src_uri.clone(),
            actual_dst_uri.clone(),
            src_size,
            dst_size,
            conflict_state,
            conflict_tx,
            progress_tx,
            label,
        )? {
            ConflictResolution::Overwrite => overwrite = true,
            ConflictResolution::Skip => {
                *items_done += 1;
                return Ok(());
            }
            ConflictResolution::Rename(new_name) => {
                if let Some(parent_uri) = actual_dst_uri.parent()
                    && let Some(parent_file) = actual_dst_file.parent()
                {
                    actual_dst_uri = parent_uri.join(&new_name);
                    actual_dst_file = parent_file.child(&new_name);
                }
            }
            ConflictResolution::CancelAll => return Err(VfsError::Cancelled),
        }
    }

    let flags = if overwrite {
        gio::FileCopyFlags::OVERWRITE | gio::FileCopyFlags::NOFOLLOW_SYMLINKS
    } else {
        gio::FileCopyFlags::NOFOLLOW_SYMLINKS
    };
    let cancellable = gio::Cancellable::new();
    let mut last_reported = 0u64;
    let current_name = src_uri.file_name().unwrap_or_default();

    src_file
        .copy(
            &actual_dst_file,
            flags,
            Some(&cancellable),
            Some(&mut |current, _total| {
                if control.is_cancelled() {
                    cancellable.cancel();
                    return;
                }
                let cur = current.max(0) as u64;
                let delta = cur.saturating_sub(last_reported);
                last_reported = cur;
                *bytes_done += delta;
                let now = Instant::now();
                if now.duration_since(*last_emit) >= PROGRESS_THROTTLE {
                    *last_emit = now;
                    let secs = now.duration_since(start).as_secs_f64().max(0.001);
                    progress_tx.try_send(OpProgress {
                        op_id,
                        label: label.to_string(),
                        state: OpState::Running,
                        bytes_done: *bytes_done,
                        bytes_total: None,
                        items_done: *items_done,
                        items_total: None,
                        current_item: Some(current_name.clone()),
                        bytes_per_sec: (*bytes_done as f64 / secs) as u64,
                        result_uri: None,
                    });
                }
            }),
        )
        .map_err(|e| {
            if control.is_cancelled() || e.matches(gio::IOErrorEnum::Cancelled) {
                VfsError::Cancelled
            } else {
                VfsError::Io(format!("copy failed for {src_uri} -> {actual_dst_uri}: {e}"))
            }
        })?;

    *items_done += 1;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn gio_move_sources(
    op_id: OpId,
    label: &str,
    sources: &[ScribaUri],
    destination_dir: &ScribaUri,
    control: &OpControl,
    conflict_state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    start: Instant,
    last_emit: &mut Instant,
) -> Result<(), VfsError> {
    let dest_root = gio::File::for_uri(destination_dir.as_str());
    let mut bytes_done = 0u64;
    let mut items_done = 0usize;

    for src_uri in sources {
        control.check_pause_or_cancel()?;
        let src_file = gio::File::for_uri(src_uri.as_str());
        let name = src_uri
            .file_name()
            .filter(|n| !n.is_empty())
            .or_else(|| src_file.basename().map(|b| b.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "item".into());
        let mut dst_uri = destination_dir.join(&name);
        let mut dst_file = dest_root.child(&name);
        let mut overwrite = false;

        if let Ok(dst_info) = dst_file.query_info(
            "standard::size",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            None::<&gio::Cancellable>,
        ) {
            let src_size = src_file
                .query_info(
                    "standard::size",
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    None::<&gio::Cancellable>,
                )
                .map(|i| i.size().max(0) as u64)
                .unwrap_or(0);
            let dst_size = dst_info.size().max(0) as u64;
            match resolve_uri_conflict(
                op_id,
                src_uri.clone(),
                dst_uri.clone(),
                src_size,
                dst_size,
                conflict_state,
                conflict_tx,
                progress_tx,
                label,
            )? {
                ConflictResolution::Overwrite => overwrite = true,
                ConflictResolution::Skip => {
                    items_done += 1;
                    continue;
                }
                ConflictResolution::Rename(new_name) => {
                    dst_uri = destination_dir.join(&new_name);
                    dst_file = dest_root.child(&new_name);
                }
                ConflictResolution::CancelAll => return Err(VfsError::Cancelled),
            }
        }

        let flags = if overwrite {
            gio::FileCopyFlags::OVERWRITE | gio::FileCopyFlags::NOFOLLOW_SYMLINKS
        } else {
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS
        };
        let cancellable = gio::Cancellable::new();
        let move_res = src_file.move_(
            &dst_file,
            flags,
            Some(&cancellable),
            None,
        );
        if let Err(err) = move_res {
            if control.is_cancelled() || err.matches(gio::IOErrorEnum::Cancelled) {
                return Err(VfsError::Cancelled);
            }
            // Fallback: copy recursively then delete source.
            gio_copy_entry_recursive(
                op_id,
                label,
                &src_file,
                src_uri,
                &dst_file,
                &dst_uri,
                control,
                conflict_state,
                conflict_tx,
                progress_tx,
                &mut bytes_done,
                &mut items_done,
                start,
                last_emit,
            )?;
            gio_delete_recursive(&src_file, control)?;
        } else {
            items_done += 1;
        }
    }
    Ok(())
}

fn gio_delete_recursive(file: &gio::File, control: &OpControl) -> Result<(), VfsError> {
    control.check_pause_or_cancel()?;
    let info = file
        .query_info(
            "standard::type",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            None::<&gio::Cancellable>,
        )
        .map_err(|e| VfsError::Io(e.to_string()))?;
    if info.file_type() == gio::FileType::Directory {
        let enumerator = file
            .enumerate_children(
                "standard::name",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                None::<&gio::Cancellable>,
            )
            .map_err(|e| VfsError::Io(e.to_string()))?;
        while let Some(child_info) = enumerator
            .next_file(None::<&gio::Cancellable>)
            .map_err(|e| VfsError::Io(e.to_string()))?
        {
            let child = file.child(child_info.name());
            gio_delete_recursive(&child, control)?;
        }
    }
    file.delete(None::<&gio::Cancellable>)
        .map_err(|e| VfsError::Io(e.to_string()))
}

#[allow(clippy::too_many_arguments)]
fn copy_entry_recursive(
    op_id: OpId,
    label: &str,
    src: &Path,
    dst: &Path,
    control: &OpControl,
    conflict_state: &mut ConflictState,
    conflict_tx: &async_channel::Sender<ConflictRequest>,
    progress_tx: &ProgressBroadcaster,
    bytes_done: &mut u64,
    bytes_total: u64,
    items_done: &mut usize,
    items_total: usize,
    start: Instant,
    last_emit: &mut Instant,
    skip_existing_check: bool,
) -> Result<(), VfsError> {
    control.check_pause_or_cancel()?;
    let meta = fs::symlink_metadata(src)?;

    if meta.file_type().is_dir() {
        if is_descendant_or_same(src, dst) {
            return Err(VfsError::Other(format!(
                "Cannot copy folder '{}' into itself.",
                src.display()
            )));
        }
        let mut actual_dst = dst.to_path_buf();
        if !skip_existing_check
            && let Ok(dst_meta) = fs::symlink_metadata(&actual_dst)
            && !dst_meta.file_type().is_dir()
        {
            match resolve_conflict(
                op_id,
                src,
                &actual_dst,
                conflict_state,
                conflict_tx,
                progress_tx,
                label,
            )? {
                ConflictResolution::Overwrite => {
                    remove_any(&actual_dst)?;
                }
                ConflictResolution::Skip => {
                    *items_done += 1;
                    return Ok(());
                }
                ConflictResolution::Rename(new_name) => {
                    let parent = actual_dst.parent().unwrap_or_else(|| Path::new("/"));
                    actual_dst = unique_copy_destination(parent, &new_name, true);
                }
                ConflictResolution::CancelAll => return Err(VfsError::Cancelled),
            }
        }
        fs::create_dir_all(&actual_dst)?;
        *items_done += 1;
        for entry in fs::read_dir(src)? {
            let de = entry?;
            copy_entry_recursive(
                op_id,
                label,
                &de.path(),
                &actual_dst.join(de.file_name()),
                control,
                conflict_state,
                conflict_tx,
                progress_tx,
                bytes_done,
                bytes_total,
                items_done,
                items_total,
                start,
                last_emit,
                skip_existing_check,
            )?;
        }
        return Ok(());
    }

    let mut actual_dst = dst.to_path_buf();
    if !skip_existing_check && (actual_dst.exists() || fs::symlink_metadata(&actual_dst).is_ok()) {
        let dst_is_dir = fs::symlink_metadata(&actual_dst)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        match resolve_conflict(
            op_id,
            src,
            &actual_dst,
            conflict_state,
            conflict_tx,
            progress_tx,
            label,
        )? {
            ConflictResolution::Overwrite => {
                if dst_is_dir {
                    remove_any(&actual_dst)?;
                }
            }
            ConflictResolution::Skip => {
                *items_done += 1;
                return Ok(());
            }
            ConflictResolution::Rename(new_name) => {
                let parent = actual_dst.parent().unwrap_or_else(|| Path::new("/"));
                let candidate = parent.join(&new_name);
                actual_dst = if candidate.exists() || fs::symlink_metadata(&candidate).is_ok() {
                    unique_copy_destination(parent, &new_name, false)
                } else {
                    candidate
                };
            }
            ConflictResolution::CancelAll => return Err(VfsError::Cancelled),
        }
    }

    let current_name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    copy_file_fast(src, &actual_dst, control, |delta| {
        *bytes_done += delta;
        let now = Instant::now();
        if now.duration_since(*last_emit) >= PROGRESS_THROTTLE {
            *last_emit = now;
            let secs = now.duration_since(start).as_secs_f64().max(0.001);
            progress_tx.try_send(OpProgress {
                op_id,
                label: label.to_string(),
                state: OpState::Running,
                bytes_done: *bytes_done,
                bytes_total: Some(bytes_total),
                items_done: *items_done,
                items_total: Some(items_total),
                current_item: Some(current_name.clone()),
                bytes_per_sec: (*bytes_done as f64 / secs) as u64,
                result_uri: None,
            });
        }
    })?;

    *items_done += 1;
    Ok(())
}

fn chmod_u_rwx_recursive(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.file_type().is_dir() {
        let mode = meta.permissions().mode() | 0o700;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        if let Ok(rd) = fs::read_dir(path) {
            for entry in rd.flatten() {
                chmod_u_rwx_recursive(&entry.path());
            }
        }
    }
}

fn remove_any(path: &Path) -> Result<(), VfsError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                chmod_u_rwx_recursive(path);
                fs::remove_dir_all(path)?;
                Ok(())
            }
            Err(err) => Err(err.into()),
        }
    } else {
        fs::remove_file(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use scriba_core::{
        Bookmark, BoxFuture, DesktopApp, FileClipboardPayload, InteropError, ThumbnailSize,
        UserDirs,
    };

    use super::*;

    struct DummyInterop;
    impl DesktopInterop for DummyInterop {
        fn trash_files(&self, _: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn restore_trashed(&self, _: &[ScribaUri]) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn empty_trash(&self) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn detect_mime(&self, _: &ScribaUri) -> BoxFuture<'_, Result<String, InteropError>> {
            Box::pin(async { Ok("application/octet-stream".into()) })
        }
        fn apps_for_mime(&self, _: &str) -> BoxFuture<'_, Result<Vec<DesktopApp>, InteropError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn open_default(
            &self,
            _: &[ScribaUri],
            _: Option<String>,
        ) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn open_with(
            &self,
            _: &str,
            _: &[ScribaUri],
            _: Option<String>,
        ) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn set_default_app(&self, _: &str, _: &str) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn user_dirs(&self) -> UserDirs {
            UserDirs {
                home: ScribaUri::from_local_path(Path::new("/tmp")),
                desktop: None,
                documents: None,
                downloads: None,
                music: None,
                pictures: None,
                videos: None,
            }
        }
        fn read_bookmarks(&self) -> Result<Vec<Bookmark>, InteropError> {
            Ok(Vec::new())
        }
        fn save_bookmarks(&self, _: &[Bookmark]) -> Result<(), InteropError> {
            Ok(())
        }
        fn watch_bookmarks(&self) -> async_channel::Receiver<Vec<Bookmark>> {
            async_channel::bounded(1).1
        }
        fn write_file_clipboard(
            &self,
            _: &FileClipboardPayload,
        ) -> BoxFuture<'_, Result<(), InteropError>> {
            Box::pin(async { Ok(()) })
        }
        fn read_file_clipboard(
            &self,
        ) -> BoxFuture<'_, Result<Option<FileClipboardPayload>, InteropError>> {
            Box::pin(async { Ok(None) })
        }
        fn request_thumbnail(
            &self,
            _: &ScribaUri,
            _: u64,
            _: ThumbnailSize,
            _: u64,
        ) -> BoxFuture<'_, Result<Option<PathBuf>, InteropError>> {
            Box::pin(async { Ok(None) })
        }
        fn resolve_file_icon_path(&self, _: &str, _: Option<&str>) -> Option<PathBuf> {
            None
        }
    }

    #[test]
    fn copy_with_conflict_rename_and_tar_gz_extract() {
        smol::block_on(async {
            let tmp = tempfile::TempDir::new().unwrap();
            let src_dir = tmp.path().join("src");
            let dst_dir = tmp.path().join("dst");
            fs::create_dir_all(&src_dir).unwrap();
            fs::create_dir_all(&dst_dir).unwrap();

            let src_file = src_dir.join("hello.txt");
            fs::write(&src_file, b"new content").unwrap();
            fs::write(dst_dir.join("hello.txt"), b"old content").unwrap();

            let queue = OpQueueEngine::new(Arc::new(DummyInterop));
            let progress_rx = queue.subscribe_progress();
            let conflict_rx = queue.subscribe_conflicts();

            let op_id = queue.enqueue(FileOperation::Copy {
                sources: vec![ScribaUri::from_local_path(&src_file)],
                destination_dir: ScribaUri::from_local_path(&dst_dir),
            });

            let req = conflict_rx.recv().await.unwrap();
            assert_eq!(req.op_id, op_id);
            req.reply
                .send((ConflictResolution::Rename("hello_copy.txt".into()), false))
                .await
                .unwrap();

            while let Ok(p) = progress_rx.recv().await {
                if p.op_id == op_id && p.state == OpState::Completed {
                    break;
                }
            }
            assert_eq!(
                fs::read_to_string(dst_dir.join("hello.txt")).unwrap(),
                "old content"
            );
            assert_eq!(
                fs::read_to_string(dst_dir.join("hello_copy.txt")).unwrap(),
                "new content"
            );

            // Create and extract a tar.gz archive safely.
            let tgz = tmp.path().join("bundle.tar.gz");
            {
                let f = fs::File::create(&tgz).unwrap();
                let enc = GzEncoder::new(f, Compression::fast());
                let mut tar = tar::Builder::new(enc);
                let mut header = tar::Header::new_gnu();
                let payload = b"from archive";
                header.set_size(payload.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, "inner/file.txt", &payload[..])
                    .unwrap();
                let mut enc = tar.into_inner().unwrap();
                enc.flush().unwrap();
            }
            let out_dir = tmp.path().join("extracted");
            extract_archive(&tgz, &out_dir, &OpControl::new(), |_, _| {}).unwrap();
            assert_eq!(
                fs::read_to_string(out_dir.join("inner/file.txt")).unwrap(),
                "from archive"
            );
        });
    }

    #[test]
    fn extracts_flat_zip_into_smart_folder_with_collision_suffix_and_single_gz() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let tmp = tempfile::TempDir::new().unwrap();
        let out_dir = tmp.path().join("out");
        fs::create_dir_all(&out_dir).unwrap();

        let zip_path = tmp.path().join("multi.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zw.start_file("a.txt", opts).unwrap();
            zw.write_all(b"alpha").unwrap();
            zw.start_file("b.txt", opts).unwrap();
            zw.write_all(b"beta").unwrap();
            zw.finish().unwrap();
        }

        let first = extract_archive(&zip_path, &out_dir, &OpControl::new(), |_, _| {}).unwrap();
        assert_eq!(first, out_dir.join("multi"));
        assert!(!out_dir.join("a.txt").exists());
        assert_eq!(fs::read_to_string(first.join("a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(first.join("b.txt")).unwrap(), "beta");

        let second = extract_archive(&zip_path, &out_dir, &OpControl::new(), |_, _| {}).unwrap();
        assert_eq!(second, out_dir.join("multi (2)"));
        assert_eq!(fs::read_to_string(second.join("a.txt")).unwrap(), "alpha");

        let gz_path = tmp.path().join("note.txt.gz");
        {
            let f = fs::File::create(&gz_path).unwrap();
            let mut enc = GzEncoder::new(f, Compression::fast());
            enc.write_all(b"hello gz").unwrap();
            enc.finish().unwrap();
        }
        let gz_out = extract_archive(&gz_path, &out_dir, &OpControl::new(), |_, _| {}).unwrap();
        assert_eq!(gz_out, out_dir.join("note.txt"));
        assert_eq!(fs::read_to_string(gz_out).unwrap(), "hello gz");

        // Verify OpQueueEngine emits result_uri for completed ExtractArchive ops.
        let engine = OpQueueEngine::new(Arc::new(DummyInterop));
        let rx = engine.subscribe_progress();
        let op_id = engine.enqueue(FileOperation::ExtractArchive {
            archive: ScribaUri::from_local_path(&zip_path),
            destination_dir: ScribaUri::from_local_path(&out_dir),
        });
        let mut completed_uri = None;
        while let Ok(prog) = rx.recv_blocking() {
            if prog.op_id != op_id {
                continue;
            }
            if prog.state == OpState::Completed {
                completed_uri = prog.result_uri;
                break;
            }
            if matches!(prog.state, OpState::Failed(_) | OpState::Cancelled) {
                panic!("unexpected op state: {:?}", prog.state);
            }
        }
        assert_eq!(
            completed_uri,
            Some(ScribaUri::from_local_path(&out_dir.join("multi (3)")))
        );
    }

    #[test]
    fn compresses_files_and_dirs_to_zip_and_tar_gz_with_collision_suffix() {
        use scriba_core::ArchiveFormat;
        let tmp = tempfile::TempDir::new().unwrap();
        let src_dir = tmp.path().join("sample");
        fs::create_dir_all(src_dir.join("nested")).unwrap();
        fs::write(src_dir.join("hello.txt"), b"hello world").unwrap();
        fs::write(src_dir.join("nested/data.bin"), b"0123456789").unwrap();

        let out_dir = tmp.path().join("archives");
        fs::create_dir_all(&out_dir).unwrap();
        let zip_target = out_dir.join("sample.zip");
        let tgz_target = out_dir.join("sample.tar.gz");

        let zip1 = compress_sources(
            std::slice::from_ref(&src_dir),
            &zip_target,
            ArchiveFormat::Zip,
            &OpControl::new(),
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(zip1, zip_target);

        let zip2 = compress_sources(
            std::slice::from_ref(&src_dir),
            &zip_target,
            ArchiveFormat::Zip,
            &OpControl::new(),
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(zip2, out_dir.join("sample (2).zip"));

        let tgz1 = compress_sources(
            std::slice::from_ref(&src_dir),
            &tgz_target,
            ArchiveFormat::TarGz,
            &OpControl::new(),
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(tgz1, tgz_target);

        // Round-trip extract both archives and verify contents.
        let unz_dir = tmp.path().join("unz");
        let unz_out = extract_archive(&zip1, &unz_dir, &OpControl::new(), |_, _| {}).unwrap();
        assert_eq!(fs::read_to_string(unz_out.join("hello.txt")).unwrap(), "hello world");
        assert_eq!(fs::read_to_string(unz_out.join("nested/data.bin")).unwrap(), "0123456789");

        let unt_dir = tmp.path().join("unt");
        let unt_out = extract_archive(&tgz1, &unt_dir, &OpControl::new(), |_, _| {}).unwrap();
        assert_eq!(fs::read_to_string(unt_out.join("hello.txt")).unwrap(), "hello world");
        assert_eq!(fs::read_to_string(unt_out.join("nested/data.bin")).unwrap(), "0123456789");

        // Ensure OpQueueEngine emits result_uri on FileOperation::Compress.
        let engine = OpQueueEngine::new(Arc::new(DummyInterop));
        let rx = engine.subscribe_progress();
        let op_id = engine.enqueue(FileOperation::Compress {
            sources: vec![ScribaUri::from_local_path(&src_dir)],
            archive_path: ScribaUri::from_local_path(&tgz_target),
            format: ArchiveFormat::TarGz,
        });
        let mut completed_uri = None;
        while let Ok(prog) = rx.recv_blocking() {
            if prog.op_id != op_id {
                continue;
            }
            if prog.state == OpState::Completed {
                completed_uri = prog.result_uri;
                break;
            }
            if matches!(prog.state, OpState::Failed(_) | OpState::Cancelled) {
                panic!("unexpected op state: {:?}", prog.state);
            }
        }
        assert_eq!(
            completed_uri,
            Some(ScribaUri::from_local_path(&out_dir.join("sample (2).tar.gz")))
        );
    }

    #[test]
    fn progress_broadcaster_delivers_to_multiple_subscribers_and_prunes_closed() {
        let broadcaster = ProgressBroadcaster::new();
        let rx1 = broadcaster.subscribe();
        let rx2 = broadcaster.subscribe();
        let rx_dropped = broadcaster.subscribe();
        drop(rx_dropped);

        broadcaster.try_send(OpProgress {
            op_id: OpId(42),
            label: "Test".into(),
            state: OpState::Completed,
            bytes_done: 10,
            bytes_total: Some(10),
            items_done: 1,
            items_total: Some(1),
            current_item: None,
            bytes_per_sec: 0,
            result_uri: None,
        });

        assert_eq!(rx1.recv_blocking().unwrap().op_id, OpId(42));
        assert_eq!(rx2.recv_blocking().unwrap().op_id, OpId(42));
        assert_eq!(broadcaster.0.lock().unwrap().len(), 2);
    }

    #[test]
    fn same_dir_copy_auto_duplicates_without_truncating_source() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = tmp.path().join("report.txt");
        fs::write(&src, b"important data").unwrap();

        let engine = OpQueueEngine::new(Arc::new(DummyInterop));
        let rx = engine.subscribe_progress();
        let op_id = engine.enqueue(FileOperation::Copy {
            sources: vec![ScribaUri::from_local_path(&src)],
            destination_dir: ScribaUri::from_local_path(tmp.path()),
        });
        while let Ok(p) = rx.recv_blocking() {
            if p.op_id == op_id && matches!(p.state, OpState::Completed | OpState::Failed(_)) {
                assert_eq!(p.state, OpState::Completed);
                break;
            }
        }
        assert_eq!(fs::read_to_string(&src).unwrap(), "important data");
        assert_eq!(
            fs::read_to_string(tmp.path().join("report (copy).txt")).unwrap(),
            "important data"
        );
    }

    #[test]
    fn copy_folder_into_itself_fails_cleanly_and_self_overwrite_is_safe() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("folder");
        let child = dir.join("sub");
        fs::create_dir_all(&child).unwrap();
        let file = dir.join("hello.txt");
        fs::write(&file, b"keep me").unwrap();

        // Direct self-overwrite in copy_file_fast must not truncate source.
        copy_file_fast(&file, &file, &OpControl::new(), |_| {}).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");

        // Copying folder into its own descendant must return an error immediately.
        let engine = OpQueueEngine::new(Arc::new(DummyInterop));
        let rx = engine.subscribe_progress();
        let op_id = engine.enqueue(FileOperation::Copy {
            sources: vec![ScribaUri::from_local_path(&dir)],
            destination_dir: ScribaUri::from_local_path(&child),
        });
        let mut failed = false;
        while let Ok(p) = rx.recv_blocking() {
            if p.op_id == op_id {
                match p.state {
                    OpState::Failed(_) => {
                        failed = true;
                        break;
                    }
                    OpState::Completed | OpState::Cancelled => break,
                    _ => {}
                }
            }
        }
        assert!(failed, "copying folder into itself must fail");
    }

    #[test]
    fn delete_permanent_removes_readonly_directory() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ro_dir = tmp.path().join("locked_dir");
        fs::create_dir_all(&ro_dir).unwrap();
        fs::write(ro_dir.join("file.txt"), b"data").unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let engine = OpQueueEngine::new(Arc::new(DummyInterop));
        let rx = engine.subscribe_progress();
        let op_id = engine.enqueue(FileOperation::DeletePermanent {
            targets: vec![ScribaUri::from_local_path(&ro_dir)],
        });
        while let Ok(p) = rx.recv_blocking() {
            if p.op_id == op_id && matches!(p.state, OpState::Completed | OpState::Failed(_)) {
                assert_eq!(p.state, OpState::Completed);
                break;
            }
        }
        assert!(!ro_dir.exists());
    }
}
