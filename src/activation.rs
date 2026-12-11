//! Bringing the window to the front on Wayland.
//!
//! Wayland compositors (KWin, Mutter, …) only let an application raise or unminimize its own window
//! when it presents an XDG activation token, which proves that the request comes from a user action.
//! The tray host passes such a token along with a tray icon click; this module forwards it to the
//! compositor via the `xdg_activation_v1` protocol, using the window's existing Wayland connection.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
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

/// Activates (raises, unminimizes and focuses) the Wayland window with the given token.
/// Returns false if the window is not a Wayland window or activation is not supported.
pub fn activate(window: &(impl HasWindowHandle + HasDisplayHandle), token: &str) -> bool {
    match try_activate(window, token) {
        Ok(()) => true,
        Err(e) => {
            log::debug!("XDG activation not possible: {e}");
            false
        }
    }
}

fn try_activate(
    window: &(impl HasWindowHandle + HasDisplayHandle),
    token: &str,
) -> anyhow::Result<()> {
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (
        window.display_handle()?.as_raw(),
        window.window_handle()?.as_raw(),
    ) else {
        anyhow::bail!("not a Wayland window");
    };
    // SAFETY: the display and surface pointers come from the live winit window, which outlives this call;
    // the backend is created as foreign (it does not take ownership of or close the display).
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let surface_id =
        unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast())? };
    let surface = WlSurface::from_id(&conn, surface_id)?;

    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let activation: XdgActivationV1 = globals.bind(&qh, 1..=1, ())?;
    activation.activate(token.to_string(), &surface);
    activation.destroy();
    queue.roundtrip(&mut State)?;
    Ok(())
}
