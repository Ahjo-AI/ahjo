//! A window's own identity, for an app that opens under another name than
//! the one its program carries (an app's profiles, [`crate::profile`]). On Windows the
//! program's icon and name are the window's until this replaces them: its
//! icon in the title bar, Alt+Tab and its taskbar button, and what a pin
//! of that button starts again. Elsewhere the program's own stand, and
//! this does nothing.

use crate::Error;
use gpui::Window;
use std::path::Path;

/// What a window pinned to the Windows taskbar is, and starts again: a
/// pin starts the program bare unless the window says otherwise.
pub struct Relaunch<'a> {
    /// The taskbar's id for the window (AppUserModelID), as the process
    /// set it (`App::set_app_identity`).
    pub app_identity: &'a str,
    /// The whole command line the pin runs: the program, quoted, and its
    /// arguments.
    pub command: &'a str,
    /// The pin's name.
    pub name: &'a str,
    /// The pin's icon, an `.ico` file; none, the program's.
    pub icon: Option<&'a Path>,
}

/// Shows the icon in the `.ico` file at `path` as `window`'s own.
#[cfg(windows)]
pub fn set_icon(window: &Window, path: &Path) -> Result<(), Error> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW, SM_CXICON,
        SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
    };
    let unset = |why: String| Error::new("icon_unset", format!("{}: {why}", path.display()));
    let hwnd = imp::hwnd(window).map_err(unset)?;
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
pub fn set_icon(_window: &Window, _path: &Path) -> Result<(), Error> {
    Ok(())
}

/// Makes a pin of `window`'s taskbar button start what `relaunch` says,
/// under its name and icon, rather than the program bare.
#[cfg(windows)]
pub fn set_relaunch(window: &Window, relaunch: &Relaunch) -> Result<(), Error> {
    use windows::Win32::Storage::EnhancedStorage::{
        PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
        PKEY_AppUserModel_RelaunchDisplayNameResource, PKEY_AppUserModel_RelaunchIconResource,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::{
        IPropertyStore, SHGetPropertyStoreForWindow,
    };
    let unset = |why: String| Error::new("relaunch_unset", why);
    let hwnd = imp::hwnd(window).map_err(unset)?;
    let icon = relaunch.icon.map(|p| format!("{},0", p.display()));
    let mut values = vec![
        (PKEY_AppUserModel_RelaunchCommand, relaunch.command),
        (PKEY_AppUserModel_RelaunchDisplayNameResource, relaunch.name),
    ];
    if let Some(icon) = &icon {
        values.push((PKEY_AppUserModel_RelaunchIconResource, icon.as_str()));
    }
    // The id goes last: the relaunch it names is whole by then.
    values.push((PKEY_AppUserModel_ID, relaunch.app_identity));
    // SAFETY: the handle is this live window's; the store is a COM object
    // on the window's thread, where the platform started COM.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreForWindow(hwnd) }.map_err(|e| unset(e.message()))?;
    for (key, text) in values {
        let value = imp::wide_value(text).map_err(|e| unset(e.message()))?;
        // SAFETY: `key` and `value` outlive the call; the store copies the
        // value, and `value` frees its own string when dropped.
        unsafe { store.SetValue(&key, &value) }.map_err(|e| unset(e.message()))?;
    }
    // SAFETY: as above.
    unsafe { store.Commit() }.map_err(|e| unset(e.message()))
}

/// Elsewhere a pin is the program's own.
#[cfg(not(windows))]
pub fn set_relaunch(_window: &Window, _relaunch: &Relaunch) -> Result<(), Error> {
    Ok(())
}

#[cfg(windows)]
mod imp {
    use gpui::Window;
    use std::mem::ManuallyDrop;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::CoTaskMemAlloc;
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::core::PWSTR;

    pub fn hwnd(window: &Window) -> Result<HWND, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(raw)) => Ok(HWND(raw.hwnd.get() as _)),
            Ok(_) => Err("the window is not a Windows window".into()),
            Err(e) => Err(format!("the window has no handle: {e}")),
        }
    }

    /// `text` as the shell's properties take a string (`VT_LPWSTR`), in
    /// memory the value frees when dropped (`PropVariantClear`).
    pub fn wide_value(text: &str) -> windows::core::Result<PROPVARIANT> {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: the block is as long as `wide`, which is copied into it
        // whole; PROPVARIANT's drop frees it with CoTaskMemFree.
        let memory = unsafe { CoTaskMemAlloc(wide.len() * 2) } as *mut u16;
        if memory.is_null() {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), memory, wide.len()) };
        Ok(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: PWSTR(memory),
                    },
                }),
            },
        })
    }
}
