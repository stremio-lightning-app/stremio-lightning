//! Event-driven X11 `_NET_WM_STATE_HIDDEN` watcher so Linux X11 minimizes pause playback
//! even when the window was already unfocused or `FocusOut` arrives before `_NET_WM_STATE_HIDDEN`.

#[cfg(target_os = "linux")]
pub(super) fn install(
    winit_window: &winit::window::Window,
    weak: &slint::Weak<crate::MainWindow>,
    shell_id: u64,
) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = winit_window.window_handle() else {
        return;
    };
    let Some(xwindow) = (match handle.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }) else {
        return;
    };
    let weak = weak.clone();
    let _ = std::thread::Builder::new()
        .name("x11-minimize".to_owned())
        .spawn(move || linux::watch_window(xwindow, weak, shell_id));
}

#[cfg(not(target_os = "linux"))]
pub(super) fn install(
    _winit_window: &winit::window::Window,
    _weak: &slint::Weak<crate::MainWindow>,
    _shell_id: u64,
) {
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn has_hidden_atom(mut atoms: impl Iterator<Item = u32>, hidden_atom: u32) -> bool {
    atoms.any(|atom| atom == hidden_atom)
}

#[cfg(target_os = "linux")]
mod linux {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask,
    };
    use x11rb::protocol::Event;

    pub(super) fn watch_window(xwindow: u32, weak: slint::Weak<crate::MainWindow>, shell_id: u64) {
        let Ok((conn, _)) = x11rb::connect(None) else {
            return;
        };
        let Some(net_wm_state) = intern(&conn, b"_NET_WM_STATE") else {
            return;
        };
        let Some(hidden_atom) = intern(&conn, b"_NET_WM_STATE_HIDDEN") else {
            return;
        };
        let mask = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
        let Ok(cookie) = conn
            .change_window_attributes(xwindow, &ChangeWindowAttributesAux::new().event_mask(mask))
        else {
            return;
        };
        if cookie.check().is_err() {
            return;
        }
        let mut was_hidden = read_hidden(&conn, xwindow, net_wm_state, hidden_atom);
        while let Ok(event) = conn.wait_for_event() {
            match event {
                Event::PropertyNotify(ev) if ev.window == xwindow && ev.atom == net_wm_state => {
                    let hidden = read_hidden(&conn, xwindow, net_wm_state, hidden_atom);
                    if hidden && !was_hidden {
                        let _ = weak.upgrade_in_event_loop(move |_| {
                            super::super::dispatch_minimize_pause(shell_id);
                        });
                    }
                    was_hidden = hidden;
                }
                Event::DestroyNotify(ev) if ev.window == xwindow => break,
                _ => {}
            }
        }
    }

    fn intern(conn: &impl Connection, name: &[u8]) -> Option<u32> {
        conn.intern_atom(false, name)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
    }

    fn read_hidden(conn: &impl Connection, xwindow: u32, prop: u32, hidden_atom: u32) -> bool {
        let Ok(cookie) = conn.get_property(false, xwindow, prop, AtomEnum::ATOM, 0, 1024) else {
            return false;
        };
        let Ok(reply) = cookie.reply() else {
            return false;
        };
        let Some(iter) = reply.value32() else {
            return false;
        };
        super::has_hidden_atom(iter, hidden_atom)
    }
}

#[cfg(test)]
mod tests {
    use super::has_hidden_atom;

    #[test]
    fn detects_net_wm_state_hidden_atom_in_property_list() {
        assert!(!has_hidden_atom([].into_iter(), 42));
        assert!(!has_hidden_atom([10, 20, 30].into_iter(), 42));
        assert!(has_hidden_atom([10, 42, 30].into_iter(), 42));
    }
}
