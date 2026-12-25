use std::time::SystemTime;

use chrono::{DateTime, Local};

/// Formats byte counts compactly for dense monospace table columns.
pub fn format_size(bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return "—".into();
    }
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} K", b / KIB)
    } else if b < GIB {
        format!("{:.1} M", b / MIB)
    } else if b < TIB {
        format!("{:.2} G", b / GIB)
    } else {
        format!("{:.2} T", b / TIB)
    }
}

/// Formats a modification timestamp as `YYYY-MM-DD HH:MM` in local time.
pub fn format_modified(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return "—".into();
    };
    let dt: DateTime<Local> = t.into();
    dt.format("%Y-%m-%d %H:%M").to_string()
}

/// Formats a Unix `st_mode` bitfield into `drwxr-xr-x` / `-rw-r--r--`.
pub fn format_unix_mode(mode: Option<u32>) -> String {
    let Some(m) = mode else {
        return "----------".into();
    };
    let file_type = match m & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o060000 => 'b',
        0o020000 => 'c',
        0o010000 => 'p',
        0o140000 => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(file_type);
    for shift in [6, 3, 0] {
        let bits = (m >> shift) & 0o7;
        s.push(if bits & 0o4 != 0 { 'r' } else { '-' });
        s.push(if bits & 0o2 != 0 { 'w' } else { '-' });
        s.push(if bits & 0o1 != 0 { 'x' } else { '-' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_size_and_mode() {
        assert_eq!(format_size(0, true), "—");
        assert_eq!(format_size(512, false), "512 B");
        assert_eq!(format_size(2048, false), "2.0 K");
        assert_eq!(format_size(5 * 1024 * 1024, false), "5.0 M");
        assert_eq!(format_unix_mode(Some(0o040755)), "drwxr-xr-x");
        assert_eq!(format_unix_mode(Some(0o100644)), "-rw-r--r--");
    }
}
