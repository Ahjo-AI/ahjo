//! The window's own pixels, read from the platform's window, never the
//! screen, so nothing of another program's is in it: on Windows
//! `PrintWindow` with its full-content flag (DirectComposition, as
//! skills/change-ahjo/try-windows.ps1 reads a window), on X11 the window's
//! image from the X server. Wayland gives a program no way to read its own
//! window back, and says so as the error. Here, not in the kit, because
//! the binary is what links the platform.
//!
//! A report stands on the whole monitor under the pointer (ADR 0008): the
//! screen's own pixels and, on Windows, the windows on it, front first, each
//! with its title and program. X11 names no windows, so a picture of its
//! screen always counts as one that may show Swarm's.

use ahjo_app_kit::capture::{Picture, Screen};
use ahjo_core::Error;
use gpui::{App, Window};

/// The monitor under the pointer as it shows now, with its windows.
pub fn screen(cx: &App) -> Result<Screen, Error> {
    #[cfg(windows)]
    return win32::screen(cx);
    #[cfg(target_os = "linux")]
    return x11::screen(cx);
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = cx;
        Err(Error::new(
            "capture_unsupported",
            "the screen is not read on this platform",
        ))
    }
}

/// What `window` shows now, read from the platform's window.
pub fn window(window: &Window) -> Result<Picture, Error> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let unsupported = |what: &str| {
        Error::new(
            "capture_unsupported",
            format!("a window on {what} cannot be captured"),
        )
    };
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| Error::new("capture_unsupported", e.to_string()))?;
    match handle.as_raw() {
        #[cfg(windows)]
        RawWindowHandle::Win32(h) => win32::capture(h.hwnd.get()),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(h) => x11::capture(h.window.get()),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xlib(h) => x11::capture(h.window as u32),
        RawWindowHandle::Wayland(_) => Err(unsupported("Wayland")),
        _ => Err(unsupported("this platform")),
    }
}

#[cfg(target_os = "linux")]
mod x11 {
    use ahjo_app_kit::capture::{Picture, Screen};
    use ahjo_core::Error;
    use gpui::{App, Bounds, point, px, size};
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder};
    use x11rb::rust_connection::RustConnection;

    fn failed(e: &dyn std::fmt::Display) -> Error {
        Error::new("capture_failed", e.to_string())
    }

    /// The monitor under the pointer, from the root window's image, which
    /// has every window on it.
    pub fn screen(cx: &App) -> Result<Screen, Error> {
        let (conn, screen) = crate::x11::connect().map_err(|system| {
            Error::new(
                "capture_unsupported",
                format!("the screen is not read on {system}"),
            )
        })?;
        let root = &conn.setup().roots[screen];
        let at = conn
            .query_pointer(root.root)
            .map_err(|e| failed(&e))?
            .reply()
            .map_err(|e| failed(&e))?;
        let monitors =
            (conn.randr_get_monitors(root.root, true).ok()).and_then(|asked| asked.reply().ok());
        // A server without RandR 1.5 has one monitor: its screen.
        let (x, y, width, height) = (monitors.iter())
            .flat_map(|m| &m.monitors)
            .map(|m| (m.x, m.y, m.width, m.height))
            .find(|&(x, y, w, h)| {
                (i32::from(x)..i32::from(x) + i32::from(w)).contains(&i32::from(at.root_x))
                    && (i32::from(y)..i32::from(y) + i32::from(h)).contains(&i32::from(at.root_y))
            })
            .unwrap_or((0, 0, root.width_in_pixels, root.height_in_pixels));
        // gpui's one X display is the whole screen, in its own pixels.
        let display = (cx.displays().first())
            .ok_or_else(|| failed(&"the app knows no display"))?
            .bounds();
        let scale = f32::from(root.width_in_pixels) / f32::from(display.size.width).max(1.);
        Ok(Screen {
            display: None,
            picture: image(&conn, root.root, (x, y), (width, height))?,
            bounds: Bounds {
                origin: point(px(f32::from(x) / scale), px(f32::from(y) / scale)),
                size: size(px(f32::from(width) / scale), px(f32::from(height) / scale)),
            },
            windows: Vec::new(),
            windows_before: Vec::new(),
            names_windows: false,
        })
    }

    /// The X window `id`'s image, from a connection of its own to the
    /// display the app is on.
    pub fn capture(id: u32) -> Result<Picture, Error> {
        let (conn, _) = x11rb::connect(None).map_err(|e| failed(&e))?;
        let geometry = conn
            .get_geometry(id)
            .map_err(|e| failed(&e))?
            .reply()
            .map_err(|e| failed(&e))?;
        image(&conn, id, (0, 0), (geometry.width, geometry.height))
    }

    /// The part of `drawable` at `at`, of this size.
    fn image(
        conn: &RustConnection,
        drawable: u32,
        at: (i16, i16),
        size: (u16, u16),
    ) -> Result<Picture, Error> {
        let image = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                drawable,
                at.0,
                at.1,
                size.0,
                size.1,
                !0,
            )
            .map_err(|e| failed(&e))?
            .reply()
            .map_err(|e| failed(&e))?;
        let (width, height) = (u32::from(size.0), u32::from(size.1));
        let pixels = (width * height) as usize;
        if !matches!(image.depth, 24 | 32) || image.data.len() < pixels * 4 {
            return Err(Error::new(
                "capture_unsupported",
                format!("the pixels are {} bits deep", image.depth),
            ));
        }
        let lsb = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
        let rgba = image.data[..pixels * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| match lsb {
                true => [p[2], p[1], p[0], 255],
                false => [p[1], p[2], p[3], 255],
            })
            .collect();
        Ok(Picture {
            rgba,
            width,
            height,
        })
    }
}

#[cfg(windows)]
mod win32 {
    use ahjo_app_kit::capture::{Picture, Screen};
    use ahjo_app_kit::pin_layer::Shown;
    use ahjo_core::Error;
    use gpui::{App, Bounds, point, px, size};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
        CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetMonitorInfoW, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClientRect, GetCursorPos, GetLayeredWindowAttributes,
        GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WINDOW_EX_STYLE,
        WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    use windows::core::{BOOL, PWSTR};

    /// PW_CLIENTONLY and PW_RENDERFULLCONTENT: the client area as
    /// DirectComposition shows it, covered or off screen as well.
    const CLIENT_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(1 | 2);

    fn failed(what: &str) -> Error {
        Error::new("capture_failed", what.to_string())
    }

    /// A picture `width` by `height` that `draw` paints, given a bitmap's
    /// context to paint on and the context of `of` (the screen's when
    /// `None`) to paint from; `refused` is said when it answers false.
    fn painted(
        of: Option<HWND>,
        width: i32,
        height: i32,
        refused: &str,
        draw: impl FnOnce(HDC, HDC) -> bool,
    ) -> Result<Picture, Error> {
        if width <= 0 || height <= 0 {
            return Err(failed("there is no area to capture"));
        }
        // SAFETY: plain GDI calls; every handle made here is released
        // before returning.
        unsafe {
            let source = GetDC(of);
            let dc = CreateCompatibleDC(Some(source));
            let bitmap = CreateCompatibleBitmap(source, width, height);
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            let drawn = draw(dc, source);
            SelectObject(dc, old);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative: top row first.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; width as usize * height as usize * 4];
            let rows = GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
            ReleaseDC(of, source);
            if !drawn {
                return Err(failed(refused));
            }
            if rows != height {
                return Err(failed("the captured pixels did not read back"));
            }
            let rgba = bgra
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[2], p[1], p[0], 255])
                .collect();
            Ok(Picture {
                rgba,
                width: width as u32,
                height: height as u32,
            })
        }
    }

    /// Window `hwnd`'s client area, printed into a bitmap of our own.
    pub fn capture(hwnd: isize) -> Result<Picture, Error> {
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        let mut rect = RECT::default();
        // SAFETY: a plain Win32 call on the app's own window.
        unsafe { GetClientRect(hwnd, &mut rect) }.map_err(|e| failed(&e.to_string()))?;
        painted(
            Some(hwnd),
            rect.right - rect.left,
            rect.bottom - rect.top,
            "PrintWindow refused the window",
            // SAFETY: both are live for the call, as `painted` holds them.
            |dc, _| unsafe { PrintWindow(hwnd, dc, CLIENT_FULL_CONTENT).as_bool() },
        )
    }

    /// The monitor under the pointer: its pixels copied from the screen,
    /// and the windows that show on it.
    pub fn screen(cx: &App) -> Result<Screen, Error> {
        let mut at = POINT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain Win32 calls that fill the structs given.
        unsafe {
            GetCursorPos(&mut at).map_err(|e| failed(&e.to_string()))?;
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return Err(failed("the monitor under the pointer did not answer"));
            }
        }
        let on = info.rcMonitor;
        let (width, height) = (on.right - on.left, on.bottom - on.top);
        // The same monitor as gpui places windows on it: its corner and
        // size in gpui's pixels, which are the screen's divided by its scale.
        let (bounds, display) = cx
            .displays()
            .into_iter()
            .map(|d| (d.bounds(), d.id()))
            .find(|(b, _)| {
                let scale = width as f32 / f32::from(b.size.width).max(1.);
                (f32::from(b.origin.x) * scale - on.left as f32).abs() < 2.
                    && (f32::from(b.origin.y) * scale - on.top as f32).abs() < 2.
            })
            .ok_or_else(|| failed("the monitor under the pointer is not one the app knows"))?;
        let scale = width as f32 / f32::from(bounds.size.width).max(1.);
        let windows_before = shown_on(on, scale)?;
        let picture = painted(
            None,
            width,
            height,
            "the screen refused to be copied",
            // SAFETY: both are live for the call, as `painted` holds them.
            |dc, screen| unsafe {
                BitBlt(
                    dc,
                    0,
                    0,
                    width,
                    height,
                    Some(screen),
                    on.left,
                    on.top,
                    SRCCOPY | CAPTUREBLT,
                )
                .is_ok()
            },
        )?;
        Ok(Screen {
            picture,
            bounds,
            display: Some(display),
            windows: shown_on(on, scale)?,
            windows_before,
            names_windows: true,
        })
    }

    /// The windows that show on the monitor at `on`, the front one first,
    /// placed from its corner in gpui's pixels.
    fn shown_on(on: RECT, scale: f32) -> Result<Vec<Shown>, Error> {
        let windows = shown()?;
        Ok(windows
            .into_iter()
            .filter(|(r, _)| {
                r.left < on.right && r.right > on.left && r.top < on.bottom && r.bottom > on.top
            })
            .map(|(r, window)| Shown {
                bounds: Bounds {
                    origin: point(
                        px((r.left - on.left) as f32 / scale),
                        px((r.top - on.top) as f32 / scale),
                    ),
                    size: size(
                        px((r.right - r.left) as f32 / scale),
                        px((r.bottom - r.top) as f32 / scale),
                    ),
                },
                ..window
            })
            .collect())
    }

    /// Programs whose windows never let what is behind them through. Any
    /// other's may, such as a terminal with a clear background, and Windows
    /// does not say which do.
    const SOLID: &[&str] = &[
        "ahjo-brain.exe",
        "ahjo-desk.exe",
        "brave.exe",
        "chrome.exe",
        "firefox.exe",
        "msedge.exe",
    ];

    /// Whether `hwnd` is laid over the screen for the eye only: clicks pass
    /// through it to the window behind, or it is wholly clear, as Wispr
    /// Flow's and NVIDIA's are (ahjo-s0xd). And whether it may be partly
    /// clear.
    fn clear(hwnd: HWND) -> (bool, bool) {
        // SAFETY: reads a window's style and layering by handle, into a
        // byte and flags that live for the call.
        unsafe {
            let style = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
            let layered = style.contains(WS_EX_LAYERED);
            let (mut alpha, mut flags) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            let read = layered
                && GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags))
                    .is_ok();
            let faded_out = read && flags.contains(LWA_ALPHA) && alpha == 0;
            (style.contains(WS_EX_TRANSPARENT) || faded_out, layered)
        }
    }

    /// Every window that shows, the front one first, with where it is on
    /// the screen; its bounds on the monitor are left to the caller. Fails
    /// when it cannot say where every window of this app's is: a report
    /// would take the picture for one without it.
    fn shown() -> Result<Vec<(RECT, Shown)>, Error> {
        unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
            // SAFETY: `out` is the vector `shown` passes for the length of
            // the enumeration, on this thread.
            let out = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
            out.push(hwnd);
            true.into()
        }
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes into `all`, which outlives the
        // call; the calls after it read windows by handle and fill buffers
        // of the sizes given.
        unsafe {
            EnumWindows(Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize))
                .map_err(|e| failed(&e.to_string()))?;
            all.into_iter()
                .filter_map(|hwnd| {
                    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                        return None;
                    }
                    // A window of another virtual desktop, or a suspended
                    // app's, is visible by name only.
                    let mut cloaked = 0u32;
                    let _ = DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAKED,
                        (&mut cloaked as *mut u32).cast(),
                        size_of::<u32>() as u32,
                    );
                    if cloaked != 0 {
                        return None;
                    }
                    let (see_through, layered) = clear(hwnd);
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    let is_own = pid == std::process::id();
                    if see_through && !is_own {
                        return None;
                    }
                    let mut title = [0u16; 512];
                    let n = GetWindowTextW(hwnd, &mut title);
                    if n <= 0 && !is_own {
                        return None;
                    }
                    let mut rect = RECT::default();
                    // What is drawn of it: a window's own rectangle takes in
                    // borders nothing is drawn in, which cover nothing.
                    let framed = DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        (&mut rect as *mut RECT).cast(),
                        size_of::<RECT>() as u32,
                    );
                    match framed.or_else(|_| GetWindowRect(hwnd, &mut rect)) {
                        Ok(()) => {}
                        Err(e) if is_own => return Some(Err(failed(&e.to_string()))),
                        Err(_) => return None,
                    }
                    let program = program(pid).unwrap_or_default();
                    let solid = SOLID.iter().any(|s| s.eq_ignore_ascii_case(&program));
                    Some(Ok((
                        rect,
                        Shown {
                            bounds: Bounds::default(),
                            title: String::from_utf16_lossy(&title[..n.max(0) as usize]).into(),
                            program: program.into(),
                            project: None,
                            is_own,
                            is_solid: solid && !layered,
                        },
                    )))
                })
                .collect()
        }
    }

    /// The file name of the program process `pid` runs ("chrome.exe").
    fn program(pid: u32) -> Option<String> {
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        // SAFETY: the process is opened to read its name only and closed
        // again; `path` is as long as `len` says.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let named = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            named.ok()?;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_string)
    }
}
