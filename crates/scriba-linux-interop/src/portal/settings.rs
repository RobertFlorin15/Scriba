use scriba_core::{PortalAppearance, PortalThemePreference, RgbColor};
use zbus::Connection;
use zbus::zvariant::{OwnedValue, Value};

/// Reads the GNOME / Freedesktop portal color-scheme and accent-color preferences
/// and streams live updates when the user changes them in System Settings.
pub fn watch_portal_appearance() -> async_channel::Receiver<PortalAppearance> {
    let (tx, rx) = async_channel::bounded(8);
    let _ = std::thread::Builder::new()
        .name("scriba-portal-settings".into())
        .spawn(move || {
            smol::block_on(async move {
                let Ok(conn) = Connection::session().await else {
                    let color_scheme = read_gsettings_color_scheme_fallback();
                    let accent_color = read_gsettings_accent_fallback();
                    let _ = tx
                        .send(PortalAppearance {
                            color_scheme,
                            accent_color,
                        })
                        .await;
                    return;
                };
                let mut color_scheme = read_color_scheme(&conn).await.unwrap_or_default();
                if color_scheme == PortalThemePreference::Default {
                    color_scheme = read_gsettings_color_scheme_fallback();
                }
                let accent_color = read_accent_color(&conn)
                    .await
                    .or_else(read_gsettings_accent_fallback);
                let mut state = PortalAppearance {
                    color_scheme,
                    accent_color,
                };
                if tx.send(state).await.is_err() {
                    return;
                }

                let Ok(proxy) = zbus::Proxy::new(
                    &conn,
                    "org.freedesktop.portal.Desktop",
                    "/org/freedesktop/portal/desktop",
                    "org.freedesktop.portal.Settings",
                )
                .await
                else {
                    return;
                };
                let Ok(mut stream) = proxy.receive_signal("SettingChanged").await else {
                    return;
                };
                while let Some(msg) = smol::stream::StreamExt::next(&mut stream).await {
                    if tx.is_closed() {
                        break;
                    }
                    let Ok((ns, key, val)) =
                        msg.body().deserialize::<(String, String, OwnedValue)>()
                    else {
                        continue;
                    };
                    let changed = if ns == "org.freedesktop.appearance" && key == "color-scheme" {
                        let next = decode_color_scheme(&val);
                        state.color_scheme = if next == PortalThemePreference::Default {
                            read_gsettings_color_scheme_fallback()
                        } else {
                            next
                        };
                        true
                    } else if ns == "org.gnome.desktop.interface" && key == "color-scheme" {
                        if let Value::Str(s) = unwrap_value(&val) {
                            state.color_scheme = parse_gsettings_color_scheme(s.as_str());
                            true
                        } else {
                            false
                        }
                    } else if ns == "org.freedesktop.appearance" && key == "accent-color" {
                        state.accent_color =
                            decode_accent_color(&val).or_else(read_gsettings_accent_fallback);
                        true
                    } else if ns == "org.gnome.desktop.interface" && key == "accent-color" {
                        if let Some(rgb) = decode_named_accent(&val) {
                            state.accent_color = Some(rgb);
                            true
                        } else {
                            false
                        }
                    } else if ns == "org.gnome.desktop.interface" && key == "gtk-theme" {
                        if let Value::Str(s) = unwrap_value(&val)
                            && let Some(rgb) = parse_yaru_theme_accent(s.as_str())
                        {
                            state.accent_color = Some(rgb);
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if changed && tx.send(state).await.is_err() {
                        break;
                    }
                }
            });
        });
    rx
}

async fn read_color_scheme(conn: &Connection) -> Result<PortalThemePreference, zbus::Error> {
    let msg = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "Read",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .await?;
    let val: OwnedValue = msg.body().deserialize()?;
    Ok(decode_color_scheme(&val))
}

async fn read_accent_color(conn: &Connection) -> Option<RgbColor> {
    if let Ok(msg) = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "Read",
            &("org.freedesktop.appearance", "accent-color"),
        )
        .await
        && let Ok(val) = msg.body().deserialize::<OwnedValue>()
        && let Some(rgb) = decode_accent_color(&val)
    {
        return Some(rgb);
    }

    if let Ok(msg) = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "Read",
            &("org.gnome.desktop.interface", "accent-color"),
        )
        .await
        && let Ok(val) = msg.body().deserialize::<OwnedValue>()
        && let Some(rgb) = decode_named_accent(&val)
    {
        return Some(rgb);
    }

    None
}

fn unwrap_value<'a>(val: &'a OwnedValue) -> &'a Value<'a> {
    let mut current: &Value<'_> = val;
    while let Value::Value(inner) = current {
        current = inner.as_ref();
    }
    current
}

fn decode_color_scheme(val: &OwnedValue) -> PortalThemePreference {
    // Portal returns nested variant `v(u)` where 1 = prefer-dark, 2 = prefer-light.
    let raw = match unwrap_value(val) {
        Value::U32(n) => Some(*n),
        _ => None,
    };
    match raw {
        Some(1) => PortalThemePreference::PreferDark,
        Some(2) => PortalThemePreference::PreferLight,
        _ => PortalThemePreference::Default,
    }
}

fn decode_accent_color(val: &OwnedValue) -> Option<RgbColor> {
    // Portal returns nested variant `v((ddd))` with normalized RGB in `[0.0, 1.0]`.
    match unwrap_value(val) {
        Value::Structure(s) => match s.fields() {
            [Value::F64(r), Value::F64(g), Value::F64(b)] => RgbColor::from_unit_f64(*r, *g, *b),
            _ => None,
        },
        _ => None,
    }
}

fn decode_named_accent(val: &OwnedValue) -> Option<RgbColor> {
    match unwrap_value(val) {
        Value::Str(s) => parse_named_accent(s.as_str()),
        _ => None,
    }
}

fn parse_named_accent(raw: &str) -> Option<RgbColor> {
    let cleaned = raw
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_ascii_lowercase();
    match cleaned.as_str() {
        "blue" => Some(RgbColor::new(0x35, 0x84, 0xe4)),
        "teal" => Some(RgbColor::new(0x21, 0x90, 0xa4)),
        "green" => Some(RgbColor::new(0x3a, 0x94, 0x4a)),
        "yellow" => Some(RgbColor::new(0xc8, 0x88, 0x00)),
        "orange" => Some(RgbColor::new(0xed, 0x5b, 0x00)),
        "red" => Some(RgbColor::new(0xe6, 0x2d, 0x42)),
        "pink" => Some(RgbColor::new(0xd5, 0x61, 0x99)),
        "purple" => Some(RgbColor::new(0x91, 0x41, 0xac)),
        "slate" => Some(RgbColor::new(0x6f, 0x83, 0x96)),
        _ => None,
    }
}

fn parse_yaru_theme_accent(raw: &str) -> Option<RgbColor> {
    let cleaned = raw
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_ascii_lowercase();
    if !cleaned.starts_with("yaru") {
        return None;
    }
    if cleaned.contains("purple") {
        Some(RgbColor::new(0x91, 0x41, 0xac))
    } else if cleaned.contains("magenta") {
        Some(RgbColor::new(0xb3, 0x4c, 0xb3))
    } else if cleaned.contains("red") {
        Some(RgbColor::new(0xda, 0x34, 0x50))
    } else if cleaned.contains("bark") {
        Some(RgbColor::new(0x78, 0x78, 0x59))
    } else if cleaned.contains("sage") {
        Some(RgbColor::new(0x65, 0x7b, 0x69))
    } else if cleaned.contains("olive") {
        Some(RgbColor::new(0x4b, 0x85, 0x01))
    } else if cleaned.contains("viridian") {
        Some(RgbColor::new(0x03, 0x87, 0x5b))
    } else if cleaned.contains("prussiangreen") {
        Some(RgbColor::new(0x30, 0x82, 0x80))
    } else if cleaned.contains("blue") {
        Some(RgbColor::new(0x00, 0x73, 0xe5))
    } else if cleaned.contains("yellow") {
        Some(RgbColor::new(0xe9, 0xb0, 0x00))
    } else if cleaned.contains("wartybrown") {
        Some(RgbColor::new(0xb3, 0x91, 0x69))
    } else {
        Some(RgbColor::new(0xe9, 0x54, 0x20))
    }
}

fn parse_gsettings_color_scheme(raw: &str) -> PortalThemePreference {
    let cleaned = raw
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_ascii_lowercase();
    match cleaned.as_str() {
        "prefer-dark" => PortalThemePreference::PreferDark,
        "prefer-light" => PortalThemePreference::PreferLight,
        _ => PortalThemePreference::Default,
    }
}

fn read_gsettings_color_scheme_fallback() -> PortalThemePreference {
    read_gsettings_value("color-scheme")
        .map(|s| parse_gsettings_color_scheme(&s))
        .unwrap_or_default()
}

fn read_gsettings_accent_fallback() -> Option<RgbColor> {
    if let Some(out) = read_gsettings_value("accent-color")
        && let Some(rgb) = parse_named_accent(&out)
    {
        return Some(rgb);
    }
    if let Some(out) = read_gsettings_value("gtk-theme")
        && let Some(rgb) = parse_yaru_theme_accent(&out)
    {
        return Some(rgb);
    }
    None
}

fn read_gsettings_value(key: &str) -> Option<String> {
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_portal_rgb_tuple_and_rejects_out_of_range() {
        let valid: OwnedValue = Value::from((
            0.568_627_476_692_199_7_f64,
            0.254_901_975_393_295_3_f64,
            0.674_509_823_322_296_1_f64,
        ))
        .try_into()
        .expect("tuple converts to OwnedValue");
        assert_eq!(decode_accent_color(&valid), Some(RgbColor::new(0x91, 0x41, 0xac)));

        let nested: OwnedValue = Value::Value(Box::new(Value::from((
            0.568_627_476_692_199_7_f64,
            0.254_901_975_393_295_3_f64,
            0.674_509_823_322_296_1_f64,
        ))))
        .try_into()
        .expect("nested variant converts to OwnedValue");
        assert_eq!(decode_accent_color(&nested), Some(RgbColor::new(0x91, 0x41, 0xac)));

        let unset: OwnedValue = Value::from((-1.0_f64, 0.5_f64, 0.5_f64))
            .try_into()
            .expect("unset tuple converts to OwnedValue");
        assert_eq!(decode_accent_color(&unset), None);
    }

    #[test]
    fn parses_gnome_and_yaru_named_accents() {
        assert_eq!(
            parse_named_accent("'purple'\n"),
            Some(RgbColor::new(0x91, 0x41, 0xac))
        );
        assert_eq!(
            parse_named_accent("\"teal\""),
            Some(RgbColor::new(0x21, 0x90, 0xa4))
        );
        assert_eq!(parse_named_accent("unknown"), None);

        assert_eq!(
            parse_yaru_theme_accent("'Yaru-purple-dark'"),
            Some(RgbColor::new(0x91, 0x41, 0xac))
        );
        assert_eq!(
            parse_yaru_theme_accent("'Yaru-dark'"),
            Some(RgbColor::new(0xe9, 0x54, 0x20))
        );
        assert_eq!(
            parse_yaru_theme_accent("'Yaru-yellow'"),
            Some(RgbColor::new(0xe9, 0xb0, 0x00))
        );
        assert_eq!(parse_yaru_theme_accent("'Adwaita-dark'"), None);

        assert_eq!(
            parse_gsettings_color_scheme("'prefer-dark'\n"),
            PortalThemePreference::PreferDark
        );
        assert_eq!(
            parse_gsettings_color_scheme("'prefer-light'"),
            PortalThemePreference::PreferLight
        );
        assert_eq!(
            parse_gsettings_color_scheme("'default'"),
            PortalThemePreference::Default
        );
    }
}
