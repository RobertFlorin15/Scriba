pub mod codec;

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use scriba_core::{ClipboardAction, FileClipboardPayload, InteropError};

use crate::clipboard::codec::{
    decode_gnome_copied_files, decode_uri_list, encode_gnome_copied_files, encode_uri_list,
};

const MIME_GNOME: &str = "x-special/gnome-copied-files";
const MIME_URI_LIST: &str = "text/uri-list";

/// Cross-session (Wayland Mutter + X11) file clipboard bridge.
#[derive(Clone, Default)]
pub struct LinuxClipboard {
    active_wl_child: Arc<Mutex<Option<Child>>>,
}

impl LinuxClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn write(&self, payload: &FileClipboardPayload) -> Result<(), InteropError> {
        let gnome_bytes = encode_gnome_copied_files(payload);
        if is_wayland() {
            // Reap/kill previous wl-copy owner cleanly.
            if let Ok(mut guard) = self.active_wl_child.lock()
                && let Some(mut prev) = guard.take()
            {
                let _ = prev.kill();
                let _ = prev.wait();
            }
            let mut child = Command::new("wl-copy")
                .args(["--type", MIME_GNOME])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| InteropError::Other(format!("failed to invoke wl-copy: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(gnome_bytes.as_bytes())?;
            }
            if let Ok(mut guard) = self.active_wl_child.lock() {
                *guard = Some(child);
            }
            Ok(())
        } else {
            let mut child = Command::new("xclip")
                .args(["-selection", "clipboard", "-t", MIME_GNOME])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| InteropError::Other(format!("failed to invoke xclip: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(gnome_bytes.as_bytes())?;
            }
            let _ = child.wait();
            let _ = encode_uri_list(&payload.uris);
            Ok(())
        }
    }

    pub fn read(&self) -> Result<Option<FileClipboardPayload>, InteropError> {
        if is_wayland() {
            let types_out = Command::new("wl-paste")
                .arg("--list-types")
                .output()
                .map_err(|e| InteropError::Other(format!("failed to invoke wl-paste: {e}")))?;
            if !types_out.status.success() {
                return Ok(None);
            }
            let types = String::from_utf8_lossy(&types_out.stdout);
            if types.lines().any(|l| l.trim() == MIME_GNOME) {
                let out = Command::new("wl-paste")
                    .args(["--no-newline", "--type", MIME_GNOME])
                    .output()
                    .map_err(|e| InteropError::Other(e.to_string()))?;
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    if let Some(payload) = decode_gnome_copied_files(&text) {
                        return Ok(Some(payload));
                    }
                }
            }
            if types.lines().any(|l| l.trim() == MIME_URI_LIST) {
                let out = Command::new("wl-paste")
                    .args(["--no-newline", "--type", MIME_URI_LIST])
                    .output()
                    .map_err(|e| InteropError::Other(e.to_string()))?;
                if out.status.success() {
                    let uris = decode_uri_list(&String::from_utf8_lossy(&out.stdout));
                    if !uris.is_empty() {
                        return Ok(Some(FileClipboardPayload {
                            action: ClipboardAction::Copy,
                            uris,
                        }));
                    }
                }
            }
            Ok(None)
        } else {
            let out = Command::new("xclip")
                .args(["-selection", "clipboard", "-o", "-t", MIME_GNOME])
                .output()
                .map_err(|e| InteropError::Other(format!("failed to invoke xclip: {e}")))?;
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(payload) = decode_gnome_copied_files(&text) {
                    return Ok(Some(payload));
                }
            }
            let out_uri = Command::new("xclip")
                .args(["-selection", "clipboard", "-o", "-t", MIME_URI_LIST])
                .output()
                .map_err(|e| InteropError::Other(e.to_string()))?;
            if out_uri.status.success() {
                let uris = decode_uri_list(&String::from_utf8_lossy(&out_uri.stdout));
                if !uris.is_empty() {
                    return Ok(Some(FileClipboardPayload {
                        action: ClipboardAction::Copy,
                        uris,
                    }));
                }
            }
            Ok(None)
        }
    }
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}
