//! Native window controls for the self-drawn titlebar (round 6).
//!
//! Round 5 drove the caption buttons and the drag region through
//! GPUI's declarative `WindowControlArea` hitboxes; on the user's
//! machine that path never fired — the whole titlebar area was dead,
//! while platform-handled edge resizing kept working. FlyingPan,
//! running on the same machine, drives its self-drawn titlebar with
//! plain element mouse handlers plus asynchronous Win32 window
//! messages instead, so this module mirrors that implementation
//! (FlyingPan `ui/backdrop.rs`): the buttons are ordinary clickable
//! elements, and every window action is *posted*, never sent
//! synchronously, so no modal size/move loop can re-enter GPUI's
//! event dispatch while it holds a borrow.
//!
//! Round 7: one half of FlyingPan's mechanism was still missing —
//! its window subclass that forwards `WM_NCLBUTTONDOWN` (caption /
//! resize hits) straight to `DefWindowProcW`. Without it, GPUI
//! 0.2.2's own window proc translates that very message back into
//! an application-level `MouseDownEvent` with an incremented click
//! count, so the drag press re-entered the titlebar handler as a
//! synthetic second click and toggled maximise on every press.
//! `ensure_titlebar_subclass` below ports that single interception
//! arm (FlyingPan `resize_subclass_proc`, `ui/backdrop.rs`).

use gpui::Window;

#[cfg(not(windows))]
pub(crate) fn get_hwnd(_window: &Window) -> Option<isize> {
    None
}

/// The window's Win32 HWND.
#[cfg(windows)]
pub(crate) fn get_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

/// Install the titlebar message subclass (Windows only,
/// idempotent per HWND). See the module docs for why the
/// `WM_NCLBUTTONDOWN` interception is required: it keeps the
/// posted caption press inside the platform's default handling —
/// exactly the arm FlyingPan's `ensure_window_subclass` installs
/// on the user's machine — instead of letting GPUI re-dispatch it
/// to the app as a second mouse press.
pub(crate) fn ensure_titlebar_subclass(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            unsafe { ensure_nc_down_subclass(hwnd) };
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(windows)]
const WM_NCDESTROY: u32 = 0x0082;
#[cfg(windows)]
const WM_NCLBUTTONDOWN: u32 = 0x00A1;
#[cfg(windows)]
const HTCAPTION: usize = 2;
#[cfg(windows)]
const HTLEFT: usize = 10;
#[cfg(windows)]
const HTBOTTOMRIGHT: usize = 17;
#[cfg(windows)]
const TITLEBAR_SUBCLASS_ID: usize = 0x4F53_4307; // "OSC\x07"

#[cfg(windows)]
unsafe fn ensure_nc_down_subclass(hwnd: isize) {
    use std::sync::atomic::{AtomicIsize, Ordering};
    static INSTALLED_HWND: AtomicIsize = AtomicIsize::new(0);
    if INSTALLED_HWND.swap(hwnd, Ordering::SeqCst) != hwnd {
        let _ = unsafe {
            SetWindowSubclass(hwnd, Some(nc_down_subclass_proc), TITLEBAR_SUBCLASS_ID, 0)
        };
    }
}

/// The one-arm port of FlyingPan's `resize_subclass_proc`:
/// caption and resize-zone non-client presses go straight to
/// `DefWindowProcW`, skipping GPUI's dispatch of the message as
/// an application mouse event; everything else continues down
/// the subclass chain untouched.
#[cfg(windows)]
unsafe extern "system" fn nc_down_subclass_proc(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _subclass_id: usize,
    _ref_data: usize,
) -> isize {
    match msg {
        WM_NCLBUTTONDOWN if wparam == HTCAPTION || (HTLEFT..=HTBOTTOMRIGHT).contains(&wparam) => unsafe {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        },
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(nc_down_subclass_proc), TITLEBAR_SUBCLASS_ID);
            DefSubclassProc(hwnd, msg, wparam, lparam)
        },
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    }
}

/// Start the native caption drag asynchronously (Aero Snap and
/// maximise-drag-restore included). `PostMessageW` keeps the modal
/// move loop out of the `on_mouse_down` handler's borrow.
pub(crate) fn start_native_drag(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            const WM_NCLBUTTONDOWN: u32 = 0x00A1;
            const HTCAPTION: usize = 2;
            unsafe {
                let mut pt = Point { x: 0, y: 0 };
                let lparam = if GetCursorPos(&mut pt) != 0 {
                    (((pt.y as u16) as isize) << 16) | ((pt.x as u16) as isize)
                } else {
                    0
                };
                ReleaseCapture();
                PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, lparam);
            }
        }
    }
    #[cfg(not(windows))]
    {
        window.start_window_move();
    }
}

/// Whether the window is currently maximised (read straight from
/// Win32 `IsZoomed`, like FlyingPan, rather than GPUI's own state).
pub(crate) fn is_native_maximized(window: &Window) -> bool {
    #[cfg(windows)]
    {
        get_hwnd(window).is_some_and(|hwnd| unsafe { IsZoomed(hwnd) != 0 })
    }
    #[cfg(not(windows))]
    {
        window.is_maximized()
    }
}

/// Toggle maximise ↔ restore asynchronously. `ShowWindowAsync` (the
/// same call GPUI uses internally) avoids a synchronous `WM_SIZE`
/// re-entering while an `on_click` borrow is held.
pub(crate) fn toggle_native_maximize(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            const SW_MAXIMIZE: i32 = 3;
            const SW_RESTORE: i32 = 9;
            unsafe {
                if IsZoomed(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_RESTORE);
                } else {
                    ShowWindowAsync(hwnd, SW_MAXIMIZE);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        window.zoom_window();
    }
}

/// Minimise the window asynchronously.
pub(crate) fn native_minimize(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            const SW_MINIMIZE: i32 = 6;
            unsafe {
                ShowWindowAsync(hwnd, SW_MINIMIZE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        window.minimize_window();
    }
}

/// Close the window asynchronously (`WM_CLOSE` posted, not sent).
pub(crate) fn native_close(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            const WM_CLOSE: u32 = 0x0010;
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
    #[cfg(not(windows))]
    {
        window.remove_window();
    }
}

/// Pop the native titlebar system menu at the cursor position,
/// asynchronously (a synchronous `TrackPopupMenu` would block inside
/// the mouse handler).
pub(crate) fn show_native_system_menu(window: &Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = get_hwnd(window) {
            // WM_POPUPSYSTEMMENU: the internal async system-menu
            // message; lParam = MAKELPARAM(x, y).
            const WM_POPUPSYSTEMMENU: u32 = 0x0313;
            unsafe {
                let mut pt = Point { x: 0, y: 0 };
                if GetCursorPos(&mut pt) != 0 {
                    let lparam = (((pt.y as u16) as usize) << 16) | ((pt.x as u16) as usize);
                    PostMessageW(hwnd, WM_POPUPSYSTEMMENU, 0, lparam as isize);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(windows)]
#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[cfg(windows)]
type SubclassProc = unsafe extern "system" fn(
    hwnd: isize,
    u_msg: u32,
    w_param: usize,
    l_param: isize,
    u_id_subclass: usize,
    dw_ref_data: usize,
) -> isize;

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn ReleaseCapture() -> i32;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn ShowWindowAsync(hwnd: isize, cmd_show: i32) -> i32;
    fn IsZoomed(hwnd: isize) -> i32;
    fn GetCursorPos(lp_point: *mut Point) -> i32;
    fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
}

#[cfg(windows)]
#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(
        hwnd: isize,
        pfn_subclass: Option<SubclassProc>,
        u_id_subclass: usize,
        dw_ref_data: usize,
    ) -> i32;
    fn RemoveWindowSubclass(
        hwnd: isize,
        pfn_subclass: Option<SubclassProc>,
        u_id_subclass: usize,
    ) -> i32;
    fn DefSubclassProc(hwnd: isize, u_msg: u32, w_param: usize, l_param: isize) -> isize;
}
