use scriba_core::PortalThemePreference;
use zbus::Connection;
use zbus::zvariant::OwnedValue;

/// Reads the GNOME / Freedesktop portal color-scheme preference and streams
/// live updates when the user toggles Light/Dark mode in System Settings.
pub fn watch_portal_color_scheme() -> async_channel::Receiver<PortalThemePreference> {
    let (tx, rx) = async_channel::bounded(8);
    let _ = std::thread::Builder::new()
        .name("scriba-portal-settings".into())
        .spawn(move || {
            smol::block_on(async move {
                let Ok(conn) = Connection::session().await else {
                    return;
                };
                if let Ok(pref) = read_color_scheme(&conn).await {
                    let _ = tx.try_send(pref);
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
                    if let Ok((ns, key, val)) =
                        msg.body().deserialize::<(String, String, OwnedValue)>()
                        && ns == "org.freedesktop.appearance"
                        && key == "color-scheme"
                    {
                        let _ = tx.try_send(decode_color_scheme(&val));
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

fn decode_color_scheme(val: &OwnedValue) -> PortalThemePreference {
    // Portal returns nested variant `v(u)` where 1 = prefer-dark, 2 = prefer-light.
    let mut current: &zbus::zvariant::Value<'_> = val;
    while let zbus::zvariant::Value::Value(inner) = current {
        current = inner.as_ref();
    }
    let raw = match current {
        zbus::zvariant::Value::U32(n) => Some(*n),
        _ => None,
    };
    match raw {
        Some(1) => PortalThemePreference::PreferDark,
        Some(2) => PortalThemePreference::PreferLight,
        _ => PortalThemePreference::Default,
    }
}
