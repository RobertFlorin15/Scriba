use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use gio::prelude::*;
use scriba_core::{DesktopApp, InteropError, ScribaUri};

/// Detects the MIME type of a local or virtual URI using `gio::content_type_guess`.
/// Never opens FIFOs, sockets, or device nodes so MIME sniffing cannot block.
pub fn detect_mime(uri: &ScribaUri) -> Result<String, InteropError> {
    if let Some(path) = uri.to_local_path() {
        let meta = fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path));
        if let Ok(ref m) = meta
            && m.file_type().is_dir()
        {
            return Ok("inode/directory".into());
        }
        let mut buf = Vec::new();
        if let Ok(ref m) = meta
            && m.file_type().is_file()
            && m.len() > 0
            && let Ok(file) = File::open(&path)
        {
            buf.reserve(4096.min(m.len() as usize));
            let _ = file.take(4096).read_to_end(&mut buf);
        }
        let data = if buf.is_empty() {
            None
        } else {
            Some(buf.as_slice())
        };
        let (ctype, _uncertain) = gio::content_type_guess(Some(path), data);
        let mime = gio::content_type_get_mime_type(&ctype)
            .map(|g| g.to_string())
            .unwrap_or_else(|| ctype.to_string());
        Ok(mime)
    } else {
        if uri.as_str().ends_with('/') {
            return Ok("inode/directory".into());
        }
        let name = uri.file_name().unwrap_or_default();
        let (ctype, _) = gio::content_type_guess(Some(name), None);
        let mime = gio::content_type_get_mime_type(&ctype)
            .map(|g| g.to_string())
            .unwrap_or_else(|| ctype.to_string());
        Ok(mime)
    }
}

/// Lists visible, deduplicated installed `.desktop` applications capable of opening `mime`.
pub fn apps_for_mime(mime: &str) -> Result<Vec<DesktopApp>, InteropError> {
    let ctype = gio::content_type_from_mime_type(mime)
        .map(|g| g.to_string())
        .unwrap_or_else(|| mime.to_string());
    let default_id = gio::AppInfo::default_for_type(&ctype, false)
        .and_then(|app| app.id())
        .map(|g| g.to_string());

    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for info in gio::AppInfo::all_for_type(&ctype) {
        let Some(id) = info.id().map(|g| g.to_string()) else {
            continue;
        };
        let is_default = default_id.as_deref() == Some(id.as_str());
        if !info.should_show() && !is_default {
            continue;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        let icon_name = info
            .icon()
            .and_then(|ic| IconExt::to_string(&ic))
            .map(|g| g.to_string());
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

/// Launches the system default application for each URI, batching URIs that share the same handler.
pub fn open_default(uris: &[ScribaUri], activation_token: Option<String>) -> Result<(), InteropError> {
    let ctx = make_launch_context(activation_token);
    let mut batches: HashMap<String, (gio::AppInfo, Vec<&str>)> = HashMap::new();
    let mut fallback: Vec<&ScribaUri> = Vec::new();

    for uri in uris {
        let default_app = detect_mime(uri)
            .ok()
            .and_then(|mime| {
                let ctype = gio::content_type_from_mime_type(&mime)
                    .map(|g| g.to_string())
                    .unwrap_or(mime);
                gio::AppInfo::default_for_type(&ctype, false)
            });
        if let Some(app) = default_app
            && let Some(id) = app.id().map(|g| g.to_string())
        {
            batches
                .entry(id)
                .or_insert_with(|| (app, Vec::new()))
                .1
                .push(uri.as_str());
        } else {
            fallback.push(uri);
        }
    }

    for (app, uri_refs) in batches.into_values() {
        app.launch_uris(&uri_refs, Some(&ctx))
            .map_err(|e| InteropError::Other(format!("failed to launch {}: {e}", app.display_name())))?;
    }
    for uri in fallback {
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
    let ctype = gio::content_type_from_mime_type(mime)
        .map(|g| g.to_string())
        .unwrap_or_else(|| mime.to_string());
    app.set_as_default_for_type(&ctype)
        .map_err(|e| InteropError::Other(format!("failed to set default app: {e}")))?;
    Ok(())
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

fn find_in_path(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.is_absolute() {
        return is_executable_file(p);
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| is_executable_file(&dir.join(bin)))
}

fn args_for_terminal(bin: &str, dir_str: &str) -> Vec<String> {
    let base = Path::new(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin);
    match base {
        "ptyxis" => vec!["--new-window".into(), "-d".into(), dir_str.into()],
        "kgx" => vec!["--working-directory".into(), dir_str.into()],
        "gnome-terminal" => vec![format!("--working-directory={dir_str}")],
        "kitty" => vec!["--directory".into(), dir_str.into()],
        "alacritty" => vec!["--working-directory".into(), dir_str.into()],
        "wezterm" => vec!["start".into(), "--cwd".into(), dir_str.into()],
        "ghostty" => vec![format!("--working-directory={dir_str}")],
        "xdg-terminal-exec" => vec![format!("--dir={dir_str}")],
        _ => Vec::new(),
    }
}

fn gnome_default_terminal() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.default-applications.terminal", "exec"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout)
        .trim()
        .trim_matches('\'')
        .trim_matches('"')
        .to_string();
    (!val.is_empty()).then_some(val)
}

/// Resolves the best installed Linux terminal emulator command and working-dir arguments.
pub fn resolve_terminal_command(dir: &Path) -> Option<(String, Vec<String>)> {
    let dir_str = dir.to_string_lossy().into_owned();
    if let Ok(term_env) = std::env::var("TERMINAL") {
        let bin = term_env.trim();
        if !bin.is_empty() && find_in_path(bin) {
            return Some((bin.to_string(), args_for_terminal(bin, &dir_str)));
        }
    }
    if find_in_path("xdg-terminal-exec") {
        return Some((
            "xdg-terminal-exec".into(),
            args_for_terminal("xdg-terminal-exec", &dir_str),
        ));
    }
    if let Some(gnome_term) = gnome_default_terminal()
        && find_in_path(&gnome_term)
    {
        let args = args_for_terminal(&gnome_term, &dir_str);
        return Some((gnome_term, args));
    }
    for bin in [
        "ptyxis",
        "kgx",
        "gnome-terminal",
        "kitty",
        "alacritty",
        "wezterm",
        "ghostty",
        "x-terminal-emulator",
    ] {
        if find_in_path(bin) {
            return Some((bin.to_string(), args_for_terminal(bin, &dir_str)));
        }
    }
    None
}

/// Spawns the detected system terminal emulator rooted at `dir_uri` (or its parent if not a dir).
pub fn open_in_terminal(dir_uri: &ScribaUri) -> Result<(), InteropError> {
    let mut path = dir_uri
        .to_local_path()
        .ok_or_else(|| InteropError::Other("cannot open terminal on non-local URI".into()))?;
    if !path.is_dir()
        && let Some(parent) = path.parent()
    {
        path = parent.to_path_buf();
    }
    if !path.is_dir() {
        return Err(InteropError::NotFound(format!(
            "directory not found: {}",
            path.display()
        )));
    }
    let (bin, args) = resolve_terminal_command(&path)
        .ok_or_else(|| InteropError::NotFound("no supported terminal emulator found in PATH".into()))?;
    let mut child = Command::new(&bin)
        .args(&args)
        .current_dir(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| InteropError::Other(format!("failed to launch {bin}: {e}")))?;
    // Reap child process in a detached thread so it never becomes a zombie.
    let _ = std::thread::Builder::new()
        .name("scriba-term-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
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
    if let Some(token) = activation_token.filter(|t| !t.trim().is_empty()) {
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

        let empty_py = tmp.path().join("empty.py");
        std::fs::write(&empty_py, b"").unwrap();
        let py_mime = detect_mime(&ScribaUri::from_local_path(&empty_py)).unwrap();
        assert!(py_mime.contains("python"), "unexpected empty mime: {py_mime}");

        let remote_dir = ScribaUri::parse("sftp://host/var/log/").unwrap();
        assert_eq!(detect_mime(&remote_dir).unwrap(), "inode/directory");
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
