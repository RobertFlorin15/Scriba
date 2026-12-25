//! Phase 3 placeholder for the dedicated GLib/GIO GVfs worker thread.
//!
//! All `!Send` GLib objects (`gio::File`, `gio::FileMonitor`, `gio::MountOperation`,
//! `gio::Cancellable`) will live strictly on the `scriba-glib-worker` thread driven
//! by `glib::MainContext::spawn_local`, communicating with GPUI via `async_channel`.
//!
//! Planned URI schemes: `smb://`, `sftp://`, `dav://`, `mtp://`, `google-drive://`,
//! `trash://`, and `admin://` (Polkit elevation).
