//! Whether what moves on screen may move.

use gpui::App;

/// Takes the choice he made in Windows' settings (Accessibility, Visual
/// effects, Animation effects). Elsewhere the app's own choice stays.
#[cfg(windows)]
pub fn follow_system(cx: &mut App) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut moves = windows::core::BOOL(1);
    let into: *mut windows::core::BOOL = &mut moves;
    // SAFETY: this question writes one BOOL, which `moves` is for the call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(into.cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    match read {
        Ok(()) => cx.set_reduce_motion(!moves.as_bool()),
        Err(e) => log::warn!("whether Windows shows animations could not be read: {e}"),
    }
}

/// Takes the system's choice; only Windows says one.
#[cfg(not(windows))]
pub fn follow_system(_: &mut App) {}
