//! Safe wrapper around `xdg_activation_v1` on a foreign Wayland display/surface.

/// Activates a foreign `wl_surface` using a caller-supplied `xdg_activation_v1` token
/// on an isolated Wayland event queue so GPUI's main queue is untouched.
///
/// # Safety
///
/// `display_ptr` must be a valid `wl_display*` and `surface_ptr` must be a valid
/// `wl_surface*` owned by that display for the duration of this call.
#[cfg(feature = "wayland")]
pub unsafe fn activate_wayland_surface_with_token(
    display_ptr: *mut std::ffi::c_void,
    surface_ptr: *mut std::ffi::c_void,
    token: &str,
) -> bool {
    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::protocol::{wl_registry, wl_surface};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    let token = token.trim();
    if display_ptr.is_null() || surface_ptr.is_null() || token.is_empty() {
        return false;
    }

    struct ActivationBindState {
        activation: Option<XdgActivationV1>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for ActivationBindState {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
                && interface == XdgActivationV1::interface().name
                && state.activation.is_none()
            {
                state.activation = Some(registry.bind::<XdgActivationV1, (), Self>(
                    name,
                    version.min(1),
                    qh,
                    (),
                ));
            }
        }
    }

    impl Dispatch<XdgActivationV1, ()> for ActivationBindState {
        fn event(
            _: &mut Self,
            _: &XdgActivationV1,
            _: <XdgActivationV1 as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
    let conn = Connection::from_backend(backend);
    let mut queue = conn.new_event_queue::<ActivationBindState>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut state = ActivationBindState { activation: None };
    if queue.roundtrip(&mut state).is_err() {
        return false;
    }
    let Some(activation) = state.activation.take() else {
        return false;
    };

    let surf_id = match unsafe {
        ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface_ptr.cast())
    } {
        Ok(id) => id,
        Err(_) => {
            activation.destroy();
            return false;
        }
    };
    let Ok(surface) = wl_surface::WlSurface::from_id(&conn, surf_id) else {
        activation.destroy();
        return false;
    };

    activation.activate(token.to_string(), &surface);
    let flushed = conn.flush().is_ok();
    activation.destroy();
    let _ = conn.flush();
    flushed
}

/// Non-Wayland stub returning `false`.
///
/// # Safety
///
/// Matches the Wayland implementation signature for callers guarded by raw handle checks.
#[cfg(not(feature = "wayland"))]
pub unsafe fn activate_wayland_surface_with_token(
    _display_ptr: *mut std::ffi::c_void,
    _surface_ptr: *mut std::ffi::c_void,
    _token: &str,
) -> bool {
    false
}
