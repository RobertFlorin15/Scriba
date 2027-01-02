//! Headless `org.freedesktop.impl.portal.FileChooser` backend daemon for Scriba.
//!
//! Runs with zero GPU/GPUI initialization (~5 MB RSS idle) and spawns
//! `scriba --file-chooser-dialog` on demand for each file picker request.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use scriba_core::{
    FileChooserChoice, FileChooserFilter, FileChooserKind, FileChooserRequest,
    FileChooserResponse, FileFilterRule, InteropError,
};
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PORTAL_BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.scriba";
const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";

type RawFilter = (String, Vec<(u32, String)>);
type RawChoice = (String, String, Vec<(String, String)>, String);

struct PortalRequestHandle {
    cancel_tx: async_channel::Sender<()>,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl PortalRequestHandle {
    async fn close(&self) {
        let _ = self.cancel_tx.try_send(());
    }
}

struct FileChooserPortalImpl {
    conn: zbus::Connection,
}

impl FileChooserPortalImpl {
    async fn handle_request(
        &self,
        handle: OwnedObjectPath,
        kind: FileChooserKind,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let request = parse_file_chooser_options(kind, title, &options);
        let (cancel_tx, cancel_rx) = async_channel::bounded::<()>(1);
        let req_obj = PortalRequestHandle { cancel_tx };
        let registered = self
            .conn
            .object_server()
            .at(&handle, req_obj)
            .await
            .is_ok();

        let result = run_dialog_process(request, cancel_rx).await;

        if registered {
            let _ = self
                .conn
                .object_server()
                .remove::<PortalRequestHandle, _>(&handle)
                .await;
        }

        match result {
            DialogOutcome::Completed(resp) => encode_file_chooser_response(resp),
            DialogOutcome::Closed => (2, HashMap::new()),
            DialogOutcome::Failed(err) => {
                tracing::warn!(error = %err, "Scriba FileChooser dialog failed");
                (1, HashMap::new())
            }
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooserPortalImpl {
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.handle_request(handle, FileChooserKind::OpenFile, title, options)
            .await
    }

    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.handle_request(handle, FileChooserKind::SaveFile, title, options)
            .await
    }

    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.handle_request(handle, FileChooserKind::SaveFiles, title, options)
            .await
    }
}

enum DialogOutcome {
    Completed(FileChooserResponse),
    Closed,
    Failed(String),
}

async fn run_dialog_process(
    request: FileChooserRequest,
    cancel_rx: async_channel::Receiver<()>,
) -> DialogOutcome {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return DialogOutcome::Failed(format!("current_exe failed: {e}")),
    };
    let payload = match serde_json::to_vec(&request) {
        Ok(b) => b,
        Err(e) => return DialogOutcome::Failed(format!("serialize request failed: {e}")),
    };

    let mut child = match Command::new(exe)
        .arg("--file-chooser-dialog")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return DialogOutcome::Failed(format!("spawn dialog failed: {e}")),
    };

    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(&payload)
    {
        let _ = child.kill();
        let _ = child.wait();
        return DialogOutcome::Failed(format!("write stdin failed: {e}"));
    }

    let child_arc = Arc::new(Mutex::new(child));
    let child_wait = Arc::clone(&child_arc);

    let wait_fut = async move {
        smol::unblock(move || {
            let mut stdout_buf = Vec::new();
            let stdout = child_wait.lock().ok().and_then(|mut c| c.stdout.take());
            if let Some(mut out) = stdout {
                let _ = out.read_to_end(&mut stdout_buf);
            }
            let status = child_wait.lock().ok().and_then(|mut c| c.wait().ok());
            match status {
                Some(s) if s.success() => match serde_json::from_slice::<FileChooserResponse>(&stdout_buf) {
                    Ok(resp) => DialogOutcome::Completed(resp),
                    Err(e) => DialogOutcome::Failed(format!("invalid dialog response JSON: {e}")),
                },
                Some(s) => DialogOutcome::Failed(format!("dialog exited with status {s}")),
                None => DialogOutcome::Failed("dialog wait failed".into()),
            }
        })
        .await
    };

    let cancel_fut = async move {
        let _ = cancel_rx.recv().await;
        if let Ok(mut c) = child_arc.lock() {
            let _ = c.kill();
        }
        DialogOutcome::Closed
    };

    smol::future::or(wait_fut, cancel_fut).await
}

/// Runs the headless `org.freedesktop.impl.portal.desktop.scriba` D-Bus service forever.
pub fn run_file_chooser_portal_daemon() -> Result<(), InteropError> {
    smol::block_on(async move {
        let conn = ConnectionBuilder::session()
            .map_err(|e| InteropError::Other(format!("D-Bus builder failed: {e}")))?
            .build()
            .await
            .map_err(|e| InteropError::Other(format!("D-Bus session connect failed: {e}")))?;

        let impl_obj = FileChooserPortalImpl { conn: conn.clone() };
        conn.object_server()
            .at(PORTAL_OBJECT_PATH, impl_obj)
            .await
            .map_err(|e| InteropError::Other(format!("serve FileChooser failed: {e}")))?;

        let flags = RequestNameFlags::DoNotQueue.into();
        conn.request_name_with_flags(PORTAL_BUS_NAME, flags)
            .await
            .map_err(|e| InteropError::Other(format!("claim {PORTAL_BUS_NAME} failed: {e}")))?;

        tracing::info!("Scriba FileChooser portal backend ready on {PORTAL_BUS_NAME}");
        loop {
            smol::Timer::after(Duration::from_secs(3600)).await;
        }
    })
}

fn unwrap_value<'a>(val: &'a OwnedValue) -> &'a Value<'a> {
    let mut cur: &Value<'_> = val;
    while let Value::Value(inner) = cur {
        cur = inner.as_ref();
    }
    cur
}

fn get_string(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let val = options.get(key)?;
    match unwrap_value(val) {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn get_bool(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|val| match unwrap_value(val) {
            Value::Bool(b) => Some(*b),
            _ => None,
        })
        .unwrap_or(false)
}

fn decode_c_path_bytes(raw: &[u8]) -> Option<PathBuf> {
    let trimmed = match raw.iter().position(|&b| b == 0) {
        Some(pos) => &raw[..pos],
        None => raw,
    };
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(trimmed.to_vec())))
}

fn get_path_bytes(options: &HashMap<String, OwnedValue>, key: &str) -> Option<PathBuf> {
    let val = options.get(key)?;
    let bytes: Vec<u8> = val.clone().try_into().ok()?;
    decode_c_path_bytes(&bytes)
}

fn get_file_names(options: &HashMap<String, OwnedValue>, key: &str) -> Vec<String> {
    let Some(val) = options.get(key) else {
        return Vec::new();
    };
    let Ok(list): Result<Vec<Vec<u8>>, _> = val.clone().try_into() else {
        return Vec::new();
    };
    list.into_iter()
        .filter_map(|raw| {
            let trimmed = match raw.iter().position(|&b| b == 0) {
                Some(pos) => &raw[..pos],
                None => &raw,
            };
            if trimmed.is_empty() {
                None
            } else {
                Some(String::from_utf8_lossy(trimmed).into_owned())
            }
        })
        .collect()
}

fn raw_to_filter(raw: RawFilter) -> FileChooserFilter {
    let rules = raw
        .1
        .into_iter()
        .filter_map(|(kind, pattern)| match kind {
            0 => Some(FileFilterRule::Glob(pattern)),
            1 => Some(FileFilterRule::Mime(pattern)),
            _ => None,
        })
        .collect();
    FileChooserFilter { name: raw.0, rules }
}

fn filter_to_raw(filter: &FileChooserFilter) -> RawFilter {
    let rules = filter
        .rules
        .iter()
        .map(|r| match r {
            FileFilterRule::Glob(pat) => (0u32, pat.clone()),
            FileFilterRule::Mime(pat) => (1u32, pat.clone()),
        })
        .collect();
    (filter.name.clone(), rules)
}

fn strip_mnemonic(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parses `org.freedesktop.impl.portal.FileChooser` method options into [`FileChooserRequest`].
pub fn parse_file_chooser_options(
    kind: FileChooserKind,
    title: String,
    options: &HashMap<String, OwnedValue>,
) -> FileChooserRequest {
    let accept_label = get_string(options, "accept_label").map(|s| strip_mnemonic(&s));
    let multiple = get_bool(options, "multiple");
    let directory = get_bool(options, "directory");
    let current_folder = get_path_bytes(options, "current_folder");
    let current_name = get_string(options, "current_name");
    let current_file = get_path_bytes(options, "current_file");
    let save_files = get_file_names(options, "files");

    let filters: Vec<FileChooserFilter> = options
        .get("filters")
        .and_then(|v| v.clone().try_into().ok())
        .map(|raws: Vec<RawFilter>| raws.into_iter().map(raw_to_filter).collect())
        .unwrap_or_default();

    let current_filter: Option<FileChooserFilter> = options
        .get("current_filter")
        .and_then(|v| v.clone().try_into().ok())
        .map(raw_to_filter);

    let choices: Vec<FileChooserChoice> = options
        .get("choices")
        .and_then(|v| v.clone().try_into().ok())
        .map(|raws: Vec<RawChoice>| {
            raws.into_iter()
                .map(|(id, label, opts, initial)| FileChooserChoice {
                    id,
                    label: strip_mnemonic(&label),
                    options: opts
                        .into_iter()
                        .map(|(oid, olabel)| (oid, strip_mnemonic(&olabel)))
                        .collect(),
                    initial,
                })
                .collect()
        })
        .unwrap_or_default();

    let effective_title = if title.trim().is_empty() {
        match (kind, directory) {
            (FileChooserKind::OpenFile, true) => "Select Folder".into(),
            (FileChooserKind::OpenFile, false) => "Open File".into(),
            (FileChooserKind::SaveFile, _) => "Save File".into(),
            (FileChooserKind::SaveFiles, _) => "Save Files".into(),
        }
    } else {
        title
    };

    FileChooserRequest {
        kind,
        title: effective_title,
        accept_label,
        multiple,
        directory,
        current_folder,
        current_name,
        current_file,
        save_files,
        filters,
        current_filter,
        choices,
    }
}

/// Encodes a [`FileChooserResponse`] into the `(response_code, vardict)` portal reply tuple.
pub fn encode_file_chooser_response(
    resp: FileChooserResponse,
) -> (u32, HashMap<String, OwnedValue>) {
    if resp.cancelled || resp.uris.is_empty() {
        return (1, HashMap::new());
    }
    let mut map: HashMap<String, OwnedValue> = HashMap::new();
    if let Ok(val) = OwnedValue::try_from(Value::from(resp.uris)) {
        map.insert("uris".into(), val);
    }
    if !resp.choices.is_empty()
        && let Ok(val) = OwnedValue::try_from(Value::from(resp.choices))
    {
        map.insert("choices".into(), val);
    }
    if let Some(ref f) = resp.current_filter
        && let Ok(val) = OwnedValue::try_from(Value::from(filter_to_raw(f)))
    {
        map.insert("current_filter".into(), val);
    }
    (0, map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_file_chooser_options_and_encodes_response() {
        let mut opts = HashMap::new();
        opts.insert(
            "accept_label".into(),
            OwnedValue::try_from(Value::from("_Save__As")).unwrap(),
        );
        opts.insert(
            "multiple".into(),
            OwnedValue::try_from(Value::from(true)).unwrap(),
        );
        opts.insert(
            "current_folder".into(),
            OwnedValue::try_from(Value::from(b"/tmp/demo\0".to_vec())).unwrap(),
        );
        opts.insert(
            "current_name".into(),
            OwnedValue::try_from(Value::from("report.pdf")).unwrap(),
        );
        let raw_filters: Vec<RawFilter> = vec![(
            "Images".into(),
            vec![(0, "*.png".into()), (1, "image/*".into())],
        )];
        opts.insert(
            "filters".into(),
            OwnedValue::try_from(Value::from(raw_filters)).unwrap(),
        );
        let raw_choices: Vec<RawChoice> = vec![
            ("overwrite".into(), "_Overwrite".into(), vec![], "true".into()),
            (
                "enc".into(),
                "Encoding".into(),
                vec![("utf8".into(), "UTF-8".into())],
                "utf8".into(),
            ),
        ];
        opts.insert(
            "choices".into(),
            OwnedValue::try_from(Value::from(raw_choices)).unwrap(),
        );

        let req = parse_file_chooser_options(FileChooserKind::SaveFile, String::new(), &opts);
        assert_eq!(req.title, "Save File");
        assert_eq!(req.accept_label.as_deref(), Some("Save_As"));
        assert!(req.multiple);
        assert_eq!(req.current_folder, Some(PathBuf::from("/tmp/demo")));
        assert_eq!(req.current_name.as_deref(), Some("report.pdf"));
        assert_eq!(req.filters.len(), 1);
        assert_eq!(req.filters[0].rules.len(), 2);
        assert_eq!(req.choices.len(), 2);
        assert_eq!(req.choices[0].label, "Overwrite");

        let (code, empty) = encode_file_chooser_response(FileChooserResponse::cancelled());
        assert_eq!(code, 1);
        assert!(empty.is_empty());

        let (ok_code, map) = encode_file_chooser_response(FileChooserResponse {
            cancelled: false,
            uris: vec!["file:///tmp/demo/report.pdf".into()],
            choices: vec![("overwrite".into(), "true".into())],
            current_filter: Some(req.filters[0].clone()),
        });
        assert_eq!(ok_code, 0);
        assert!(map.contains_key("uris"));
        assert!(map.contains_key("choices"));
        assert!(map.contains_key("current_filter"));
    }
}
