//! Whether an app has a screen to open its window on.

/// Ends the app, saying why, when Linux names no X display. gpui then runs
/// on without a window, so a person who starts the app over ssh sees neither
/// a window nor a word. The apps are built for X11 only, which WSLg and
/// Wayland desktops (through Xwayland) offer too.
pub fn require(app: &str) {
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        eprintln!(
            "{app}: there is no screen to open a window on (DISPLAY is not set). \
             Start it from a desktop session, or a WSL terminal with WSLg."
        );
        std::process::exit(1);
    }
}
