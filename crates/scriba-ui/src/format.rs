use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, Utc};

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

/// Formats a modification timestamp as `YYYY-MM-DD HH:MM` in local time without panicking
/// on out-of-range `SystemTime` values.
pub fn format_modified(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return "—".into();
    };
    let (secs, nanos) = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => match i64::try_from(d.as_secs()) {
            Ok(s) => (s, d.subsec_nanos()),
            Err(_) => return "—".into(),
        },
        Err(err) => {
            let d = err.duration();
            let neg_secs = match i64::try_from(d.as_secs()) {
                Ok(s) => s,
                Err(_) => return "—".into(),
            };
            if d.subsec_nanos() == 0 {
                match neg_secs.checked_neg() {
                    Some(s) => (s, 0),
                    None => return "—".into(),
                }
            } else {
                match neg_secs.checked_add(1).and_then(i64::checked_neg) {
                    Some(s) => (s, 1_000_000_000 - d.subsec_nanos()),
                    None => return "—".into(),
                }
            }
        }
    };
    let Some(utc) = DateTime::<Utc>::from_timestamp(secs, nanos) else {
        return "—".into();
    };
    let dt: DateTime<Local> = utc.with_timezone(&Local);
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

    #[test]
    fn format_modified_handles_extreme_system_times() {
        use std::time::Duration;
        assert_eq!(format_modified(None), "—");
        let far_future = UNIX_EPOCH + Duration::from_secs(u64::MAX / 2);
        assert_eq!(format_modified(Some(far_future)), "—");
        let far_past = UNIX_EPOCH - Duration::from_secs(u64::MAX / 2);
        assert_eq!(format_modified(Some(far_past)), "—");
        let epoch = format_modified(Some(UNIX_EPOCH));
        assert!(epoch.len() == 16 && epoch.contains('-'));
    }
}
