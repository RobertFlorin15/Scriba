pub mod codec;

use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use scriba_core::{ClipboardAction, FileClipboardPayload, InteropError};

use crate::clipboard::codec::{decode_gnome_copied_files, decode_uri_list, encode_gnome_copied_files};

const MIME_GNOME: &str = "x-special/gnome-copied-files";
const MIME_URI_LIST: &str = "text/uri-list";
const MIME_KDE_CUT: &str = "application/x-kde-cutselection";
const CMD_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct ClipboardState {
    active_wl_child: Option<Child>,
    cached_payload: Option<FileClipboardPayload>,
}

/// Cross-session (Wayland Mutter + X11) file clipboard bridge.
#[derive(Clone, Default)]
pub struct LinuxClipboard {
    state: Arc<Mutex<ClipboardState>>,
}

impl LinuxClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn write(&self, payload: &FileClipboardPayload) -> Result<(), InteropError> {
        if payload.uris.is_empty() {
            return Ok(());
        }
        let gnome_bytes = encode_gnome_copied_files(payload);

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_payload = Some(payload.clone());

        if is_wayland() {
            // Reap/kill previous wl-copy owner cleanly while holding the lock.
            if let Some(mut prev) = guard.active_wl_child.take() {
                let _ = prev.kill();
                let _ = prev.wait();
            }

            let spawn_res = Command::new("wl-copy")
                .args(["--foreground", "--type", MIME_GNOME])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();

            let mut child = match spawn_res {
                Ok(c) => c,
                Err(err) => {
                    tracing::warn!(error = %err, "wl-copy unavailable; using in-process file clipboard fallback");
                    return Ok(());
                }
            };

            if let Some(mut stdin) = child.stdin.take()
                && let Err(err) = stdin.write_all(gnome_bytes.as_bytes())
            {
                let _ = child.kill();
                let _ = child.wait();
                tracing::warn!(error = %err, "failed writing to wl-copy stdin; using in-process fallback");
                return Ok(());
            }

            std::thread::sleep(Duration::from_millis(25));
            match child.try_wait() {
                Ok(None) => {
                    guard.active_wl_child = Some(child);
                }
                Ok(Some(status)) => {
                    tracing::warn!(%status, "wl-copy exited immediately; keeping in-process fallback");
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    tracing::warn!(error = %err, "wl-copy wait check failed; keeping in-process fallback");
                }
            }
            Ok(())
        } else {
            let mut cmd = Command::new("xclip");
            cmd.args(["-selection", "clipboard", "-t", MIME_GNOME]);
            match run_command_with_stdin_timeout(cmd, gnome_bytes.as_bytes(), CMD_TIMEOUT) {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    tracing::warn!(%status, "xclip write returned non-zero status; keeping in-process fallback");
                }
                Err(err) => {
                    tracing::warn!(error = %err, "xclip write failed; keeping in-process fallback");
                }
            }
            Ok(())
        }
    }

    pub fn read(&self) -> Result<Option<FileClipboardPayload>, InteropError> {
        let cached = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if is_wayland()
                && let Some(child) = guard.active_wl_child.as_mut()
            {
                match child.try_wait() {
                    Ok(None) => return Ok(guard.cached_payload.clone()),
                    Ok(Some(_)) | Err(_) => {
                        guard.active_wl_child = None;
                        guard.cached_payload = None;
                    }
                }
            }
            guard.cached_payload.clone()
        };

        if is_wayland() {
            let mut types_cmd = Command::new("wl-paste");
            types_cmd.arg("--list-types");
            let types_out = match run_command_with_timeout(types_cmd, CMD_TIMEOUT) {
                Ok(out) => out,
                Err(err) => {
                    tracing::warn!(error = %err, "wl-paste --list-types failed");
                    return Ok(cached);
                }
            };
            if !types_out.0.success() {
                return Ok(None);
            }
            let types = String::from_utf8_lossy(&types_out.1);
            let has_type = |mime: &str| types.lines().any(|l| l.trim() == mime);

            if has_type(MIME_GNOME) {
                let mut cmd = Command::new("wl-paste");
                cmd.args(["--no-newline", "--type", MIME_GNOME]);
                match run_command_with_timeout(cmd, CMD_TIMEOUT) {
                    Ok((status, stdout)) if status.success() => {
                        let text = String::from_utf8_lossy(&stdout);
                        if let Some(payload) = decode_gnome_copied_files(&text) {
                            return Ok(Some(payload));
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "wl-paste gnome-copied-files failed");
                        return Ok(cached);
                    }
                }
            }

            if has_type(MIME_URI_LIST) {
                let mut cmd = Command::new("wl-paste");
                cmd.args(["--no-newline", "--type", MIME_URI_LIST]);
                match run_command_with_timeout(cmd, CMD_TIMEOUT) {
                    Ok((status, stdout)) if status.success() => {
                        let uris = decode_uri_list(&String::from_utf8_lossy(&stdout));
                        if !uris.is_empty() {
                            let action = if has_type(MIME_KDE_CUT) {
                                let mut kde_cmd = Command::new("wl-paste");
                                kde_cmd.args(["--no-newline", "--type", MIME_KDE_CUT]);
                                match run_command_with_timeout(kde_cmd, CMD_TIMEOUT) {
                                    Ok((st, out))
                                        if st.success()
                                            && String::from_utf8_lossy(&out)
                                                .trim()
                                                .trim_matches('\0')
                                                == "1" =>
                                    {
                                        ClipboardAction::Cut
                                    }
                                    _ => ClipboardAction::Copy,
                                }
                            } else {
                                ClipboardAction::Copy
                            };
                            return Ok(Some(FileClipboardPayload { action, uris }));
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "wl-paste text/uri-list failed");
                        return Ok(cached);
                    }
                }
            }
            Ok(None)
        } else {
            let mut cmd = Command::new("xclip");
            cmd.args(["-selection", "clipboard", "-o", "-t", MIME_GNOME]);
            match run_command_with_timeout(cmd, CMD_TIMEOUT) {
                Ok((status, stdout)) if status.success() => {
                    let text = String::from_utf8_lossy(&stdout);
                    if let Some(payload) = decode_gnome_copied_files(&text) {
                        return Ok(Some(payload));
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "xclip read gnome-copied-files failed");
                    return Ok(cached);
                }
            }

            let mut uri_cmd = Command::new("xclip");
            uri_cmd.args(["-selection", "clipboard", "-o", "-t", MIME_URI_LIST]);
            match run_command_with_timeout(uri_cmd, CMD_TIMEOUT) {
                Ok((status, stdout)) if status.success() => {
                    let uris = decode_uri_list(&String::from_utf8_lossy(&stdout));
                    if !uris.is_empty() {
                        let mut kde_cmd = Command::new("xclip");
                        kde_cmd.args(["-selection", "clipboard", "-o", "-t", MIME_KDE_CUT]);
                        let action = match run_command_with_timeout(kde_cmd, CMD_TIMEOUT) {
                            Ok((st, out))
                                if st.success()
                                    && String::from_utf8_lossy(&out).trim().trim_matches('\0')
                                        == "1" =>
                            {
                                ClipboardAction::Cut
                            }
                            _ => ClipboardAction::Copy,
                        };
                        return Ok(Some(FileClipboardPayload { action, uris }));
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "xclip read text/uri-list failed");
                    return Ok(cached);
                }
            }
            Ok(None)
        }
    }
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn run_command_with_timeout(
    mut cmd: Command,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>), InteropError> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| InteropError::Other(format!("failed to spawn command: {e}")))?;

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    return Err(InteropError::Other("clipboard command timed out".into()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stdout_handle {
                    let _ = h.join();
                }
                return Err(InteropError::Other(format!("clipboard wait failed: {err}")));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status, stdout))
}

fn run_command_with_stdin_timeout(
    mut cmd: Command,
    input: &[u8],
    timeout: Duration,
) -> Result<ExitStatus, InteropError> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| InteropError::Other(format!("failed to spawn command: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(InteropError::Other("clipboard command timed out".into()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(InteropError::Other(format!("clipboard wait failed: {err}")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_timeout_kills_and_returns_err() {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        let err = run_command_with_timeout(cmd, Duration::from_millis(80));
        assert!(err.is_err());
    }

    #[test]
    fn command_timeout_captures_stdout() {
        let mut cmd = Command::new("printf");
        cmd.arg("hello-clipboard");
        let (status, out) = run_command_with_timeout(cmd, Duration::from_secs(2)).unwrap();
        assert!(status.success());
        assert_eq!(out, b"hello-clipboard");
    }
}
