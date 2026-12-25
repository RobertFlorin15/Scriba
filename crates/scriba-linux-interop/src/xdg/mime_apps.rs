use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use gio::prelude::*;
use scriba_core::{DesktopApp, InteropError, ScribaUri};

/// Detects the MIME type of a local or virtual URI using `gio::content_type_guess`.
pub fn detect_mime(uri: &ScribaUri) -> Result<String, InteropError> {
    if let Some(path) = uri.to_local_path() {
        if path.is_dir() {
            return Ok("inode/directory".into());
        }
        let mut buf = Vec::with_capacity(4096);
        if let Ok(file) = File::open(&path) {
            let _ = file.take(4096).read_to_end(&mut buf);
        }
        let data = if buf.is_empty() { None } else { Some(buf.as_slice()) };
        let (ctype, _uncertain) = gio::content_type_guess(Some(path), data);
        let mime = gio::content_type_get_mime_type(&ctype)
            .map(|g| g.to_string())
            .unwrap_or_else(|| ctype.to_string());
        Ok(mime)
    } else {
        let name = uri.file_name().unwrap_or_default();
        let (ctype, _) = gio::content_type_guess(Some(name), None);
        let mime = gio::content_type_get_mime_type(&ctype)
            .map(|g| g.to_string())
            .unwrap_or_else(|| ctype.to_string());
        Ok(mime)
    }
}

/// Lists installed `.desktop` applications capable of opening `mime`.
pub fn apps_for_mime(mime: &str) -> Result<Vec<DesktopApp>, InteropError> {
    let ctype = gio::content_type_from_mime_type(mime)
        .map(|g| g.to_string())
        .unwrap_or_else(|| mime.to_string());
    let default_id = gio::AppInfo::default_for_type(&ctype, false)
        .and_then(|app| app.id())
        .map(|g| g.to_string());

    let mut apps = Vec::new();
    for info in gio::AppInfo::all_for_type(&ctype) {
        let Some(id) = info.id().map(|g| g.to_string()) else {
            continue;
        };
        let is_default = default_id.as_deref() == Some(id.as_str());
        let icon_name = info.icon().and_then(|ic| IconExt::to_string(&ic)).map(|g| g.to_string());
        apps.push(DesktopApp {
            id,
            name: info.display_name().to_string(),
            icon_name,
            is_default,
        });
    }
    apps.sort_by_key(|a| !a.is_default);
    Ok(apps)
}

/// Launches the system default application for each URI.
pub fn open_default(uris: &[ScribaUri], activation_token: Option<String>) -> Result<(), InteropError> {
    let ctx = make_launch_context(activation_token);
    for uri in uris {
        gio::AppInfo::launch_default_for_uri(uri.as_str(), Some(&ctx))
            .map_err(|e| InteropError::Other(format!("failed to open {uri}: {e}")))?;
    }
    Ok(())
}

/// Launches a specific `.desktop` application ID for the given URIs.
pub fn open_with(
    app_id: &str,
    uris: &[ScribaUri],
    activation_token: Option<String>,
) -> Result<(), InteropError> {
    let app = find_app_info(app_id)
        .ok_or_else(|| InteropError::NotFound(format!("application not found: {app_id}")))?;
    let ctx = make_launch_context(activation_token);
    let uri_refs: Vec<&str> = uris.iter().map(ScribaUri::as_str).collect();
    app.launch_uris(&uri_refs, Some(&ctx))
        .map_err(|e| InteropError::Other(format!("failed to launch {app_id}: {e}")))?;
    Ok(())
}

/// Sets the default MIME handler in `~/.config/mimeapps.list`.
pub fn set_default_app(mime: &str, app_id: &str) -> Result<(), InteropError> {
    let app = find_app_info(app_id)
        .ok_or_else(|| InteropError::NotFound(format!("application not found: {app_id}")))?;
    app.set_as_default_for_type(mime)
        .map_err(|e| InteropError::Other(format!("failed to set default app: {e}")))?;
    Ok(())
}

fn find_in_path(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

/// Resolves the best installed Linux terminal emulator command and working-dir arguments.
pub fn resolve_terminal_command(dir: &Path) -> Option<(String, Vec<String>)> {
    let dir_str = dir.to_string_lossy().into_owned();
    let candidates: &[(&str, Vec<String>)] = &[
        ("ptyxis", vec!["--new-window".into(), "-d".into(), dir_str.clone()]),
        ("kgx", vec!["--working-directory".into(), dir_str.clone()]),
        ("gnome-terminal", vec![format!("--working-directory={dir_str}")]),
        ("kitty", vec!["--directory".into(), dir_str.clone()]),
        ("alacritty", vec!["--working-directory".into(), dir_str.clone()]),
        ("wezterm", vec!["start".into(), "--cwd".into(), dir_str.clone()]),
        ("ghostty", vec![format!("--working-directory={dir_str}")]),
        ("x-terminal-emulator", Vec::new()),
    ];
    candidates
        .iter()
        .find(|(bin, _)| find_in_path(bin))
        .map(|(bin, args)| ((*bin).to_string(), args.clone()))
}

/// Spawns the detected system terminal emulator rooted at `dir_uri` (or its parent if it is a file).
pub fn open_in_terminal(dir_uri: &ScribaUri) -> Result<(), InteropError> {
    let mut path = dir_uri
        .to_local_path()
        .ok_or_else(|| InteropError::Other("cannot open terminal on non-local URI".into()))?;
    if path.is_file()
        && let Some(parent) = path.parent()
    {
        path = parent.to_path_buf();
    }
    if !path.exists() {
        return Err(InteropError::NotFound(format!(
            "directory not found: {}",
            path.display()
        )));
    }
    let (bin, args) = resolve_terminal_command(&path)
        .ok_or_else(|| InteropError::NotFound("no supported terminal emulator found in PATH".into()))?;
    Command::new(&bin)
        .args(&args)
        .current_dir(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| InteropError::Other(format!("failed to launch {bin}: {e}")))?;
    Ok(())
}

fn find_app_info(app_id: &str) -> Option<gio::AppInfo> {
    if let Some(desktop) = gio_unix::DesktopAppInfo::new(app_id) {
        return Some(desktop.upcast());
    }
    gio::AppInfo::all()
        .into_iter()
        .find(|a| a.id().is_some_and(|id| id == app_id))
}

fn make_launch_context(activation_token: Option<String>) -> gio::AppLaunchContext {
    let ctx = gio::AppLaunchContext::new();
    if let Some(token) = activation_token {
        ctx.setenv("XDG_ACTIVATION_TOKEN", &token);
        ctx.setenv("DESKTOP_STARTUP_ID", &token);
    }
    ctx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_directory_and_common_mime_types() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir_uri = ScribaUri::from_local_path(tmp.path());
        assert_eq!(detect_mime(&dir_uri).unwrap(), "inode/directory");

        let json_path = tmp.path().join("data.json");
        std::fs::write(&json_path, b"{\"ok\":true}").unwrap();
        let json_mime = detect_mime(&ScribaUri::from_local_path(&json_path)).unwrap();
        assert!(json_mime.contains("json"), "unexpected mime: {json_mime}");

        let rs_path = tmp.path().join("main.rs");
        std::fs::write(&rs_path, b"fn main() {}\n").unwrap();
        let rs_mime = detect_mime(&ScribaUri::from_local_path(&rs_path)).unwrap();
        assert!(
            rs_mime.contains("rust") || rs_mime.starts_with("text/"),
            "unexpected mime: {rs_mime}"
        );
    }

    #[test]
    fn resolve_terminal_command_finds_installed_terminal() {
        let tmp = tempfile::TempDir::new().unwrap();
        if let Some((bin, args)) = resolve_terminal_command(tmp.path()) {
            assert!(!bin.is_empty());
            if bin != "x-terminal-emulator" {
                let path_str = tmp.path().to_string_lossy();
                assert!(args.iter().any(|a| a.contains(path_str.as_ref())));
            }
        }
    }
}
