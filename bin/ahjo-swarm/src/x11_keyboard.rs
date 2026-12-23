//! No window manager gives the keyboard to a window laid over the screen, so
//! on X11 the pin layer takes it, and gives it back when it goes.

use gpui::{Pixels, Point, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::error::Error;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt, EventMask, InputFocus, MapState,
};

/// `at` is the layer's corner, where gpui opens it two pixels to the right,
/// and `scale` the screen's pixels for each of its own.
pub fn take(window: &Window, at: Point<Pixels>, scale: f32) {
    let id = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
        Ok(RawWindowHandle::Xlib(h)) => h.window as u32,
        _ => return,
    };
    let corner = (
        (f32::from(at.x) * scale).round() as i32,
        (f32::from(at.y) * scale).round() as i32,
    );
    // It waits for the server, which waits for the app to draw.
    let started = std::thread::Builder::new()
        .name("pin-layer-keyboard".into())
        .spawn(move || {
            if let Err(e) = hold(id, corner) {
                log::warn!("the report's window did not take the keyboard: {e}");
            }
        });
    if let Err(e) = started {
        log::warn!("the report's window did not take the keyboard: {e}");
    }
}

fn hold(id: u32, corner: (i32, i32)) -> Result<(), Box<dyn Error>> {
    let (conn, _) = x11rb::connect(None)?;
    let events = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
    conn.change_window_attributes(id, &events)?.check()?;
    let place = ConfigureWindowAux::new().x(corner.0).y(corner.1);
    conn.configure_window(id, &place)?.check()?;
    // The keyboard goes to no window that does not show yet.
    let mut shows = false;
    for _ in 0..200 {
        shows = conn.get_window_attributes(id)?.reply()?.map_state == MapState::VIEWABLE;
        if shows {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !shows {
        return Err("it does not show".into());
    }
    let before = conn.get_input_focus()?.reply()?.focus;
    conn.set_input_focus(InputFocus::POINTER_ROOT, id, x11rb::CURRENT_TIME)?
        .check()?;
    while !matches!(conn.wait_for_event()?, Event::DestroyNotify(e) if e.window == id) {}
    // Back to who had it, unless another window has it by now. The
    // server's own two answers stand for no window.
    let now = conn.get_input_focus()?.reply()?.focus;
    if now <= u32::from(InputFocus::POINTER_ROOT) && before > now {
        // Its window may have gone too.
        let _ = conn
            .set_input_focus(InputFocus::POINTER_ROOT, before, x11rb::CURRENT_TIME)?
            .check();
    }
    Ok(())
}
