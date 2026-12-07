// Detect whether the foreground window is osu! or this app itself (Windows).
// All checks use direct Win32 calls (no sysinfo process-table refresh) so they
// are cheap enough to call on every global-shortcut trigger.
//
// Moved from the Tauri app's `src-tauri/src/foreground.rs`. The only change:
// `is_self_focused` no longer takes a Tauri `AppHandle` (the parameter was
// always unused — the check is purely PID-based).

#[cfg(windows)]
pub fn is_osu_focused() -> bool {
    match foreground_process_name() {
        Some(n) => {
            let lower = n.to_lowercase();
            lower.starts_with("osu") && n.len() <= 12
        }
        None => false,
    }
}

/// Whether this app's own process owns the foreground window. Compared by PID
/// (not by the main window's HWND) because decorum's overlay titlebar means
/// GetForegroundWindow may return the overlay/child window rather than the
/// webview window — but all belong to this process, so a PID match is both
/// robust and cheap.
#[cfg(windows)]
pub fn is_self_focused() -> bool {
    let Some(fg_pid) = foreground_pid() else {
        return false;
    };
    unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() == fg_pid }
}

/// Resolve the foreground window's PID (Windows).
#[cfg(windows)]
fn foreground_pid() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid as *mut u32);
        if pid == 0 {
            return None;
        }
        Some(pid)
    }
}

/// Resolve the foreground window's process exe name (base name, e.g. "osu!.exe")
/// via Win32 OpenProcess + QueryFullProcessImageNameW. This is a single targeted
/// query (microseconds), unlike sysinfo's System::refresh_all() which rescans
/// the entire process table (tens of ms) — the prior sysinfo version made every
/// shortcut trigger pay that cost.
#[cfg(windows)]
fn foreground_process_name() -> Option<String> {
    let pid = foreground_pid()?;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        // 260 (MAX_PATH) is plenty for an exe path; resize if truncated.
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        // Base name (file stem), e.g. "C:\...\osu!.exe" -> "osu!".
        let base = std::path::Path::new(&full)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());
        base
    }
}

#[cfg(not(windows))]
pub fn is_osu_focused() -> bool {
    false
}

#[cfg(not(windows))]
pub fn is_self_focused() -> bool {
    false
}
