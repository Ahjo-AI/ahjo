//! A window's own icon, read from an `.ico` file, for an app that opens
//! under another name than the one its program carries (Ahjo Desk's
//! profiles). On Windows the program's icon is the window's until this
//! replaces it: in the title bar, Alt+Tab and the window's taskbar button.
//! Elsewhere the program's own stands, and this does nothing.

use crate::Error;
use gpui::Window;
use std::path::Path;

/// Shows the icon in the `.ico` file at `path` as `window`'s own.
#[cfg(windows)]
pub fn set(window: &Window, path: &Path) -> Result<(), Error> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW, SM_CXICON,
        SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
    };
    let unset = |why: String| Error::new("icon_unset", format!("{}: {why}", path.display()));
    let hwnd = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(raw)) => HWND(raw.hwnd.get() as _),
        Ok(_) => return Err(unset("the window is not a Windows window".into())),
        Err(e) => return Err(unset(format!("the window has no handle: {e}"))),
    };
    let file = windows::core::HSTRING::from(path.as_os_str());
    // The taskbar and Alt+Tab take the large one, the title bar the small.
    for (which, w, h) in [
        (ICON_BIG, SM_CXICON, SM_CYICON),
        (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
    ] {
        // SAFETY: `file` is a null-terminated wide string that outlives the
        // call; the icon it returns is the window's from here on, and lives
        // as long as the process, as the program's own does.
        let icon = unsafe {
            LoadImageW(
                None,
                &file,
                IMAGE_ICON,
                GetSystemMetrics(w),
                GetSystemMetrics(h),
                LR_LOADFROMFILE,
            )
        }
        .map_err(|e| unset(e.message()))?;
        // SAFETY: the handle is this live window's, borrowed for the call.
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(which as usize)),
                Some(LPARAM(icon.0 as isize)),
            )
        };
    }
    Ok(())
}

/// Elsewhere the program's own icon stands.
#[cfg(not(windows))]
pub fn set(_window: &Window, _path: &Path) -> Result<(), Error> {
    Ok(())
}
