//! Shared Win32 window, DWM, tray-wake, autostart, and single-instance helpers
//! for the `mono` Windows utility suite.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, POINT, RECT, WAIT_OBJECT_0,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, RedrawWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    RDW_ALLCHILDREN, RDW_FRAME, RDW_INTERNALPAINT, RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateEventW, CreateMutexW, GetCurrentThreadId, OpenEventW, OpenMutexW,
    SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetCursorPos, GetForegroundWindow, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_PAINT,
};

const RUN_REG_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Applies Windows 11 dark DWM chrome, rounded corners, and subtle `#222228` border.
pub fn apply_dwm_style(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let dark: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let corner: u32 = DWMWCP_ROUND as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        // Subtle monochrome zinc border (#222228 in 0x00BBGGRR)
        let border_col: u32 = 0x0028_2222;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_col as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn set_hwnd_topmost(hwnd_raw: isize, topmost: bool) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd_raw as HWND,
            if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn get_foreground_hwnd() -> isize {
    unsafe { GetForegroundWindow() as isize }
}

pub fn is_window_visible(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe { IsWindowVisible(hwnd_raw as HWND) != 0 && IsIconic(hwnd_raw as HWND) == 0 }
}

/// Moves the window off-screen before Frame 0 when starting `--minimized`,
/// so `eframe`'s automatic Frame 0 `set_visible(true)` never flashes on-screen.
pub fn park_hwnd_offscreen(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd_raw as HWND,
            null_mut(),
            -32000,
            -32000,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Centers the window on the monitor currently containing the cursor, safely clamping
/// even when the monitor work area is smaller than the window.
pub fn position_hwnd_on_cursor_monitor(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return;
        }
        let w = (rect.right - rect.left).max(320);
        let h = (rect.bottom - rect.top).max(240);

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            let work = mi.rcWork;
            let work_w = work.right - work.left;
            let work_h = work.bottom - work.top;
            let x = work.left + (work_w - w) / 2;
            let y = work.top + (work_h - h) / 2;
            let min_x = work.left + 12;
            let max_x = work.right - w - 12;
            let clamped_x = if min_x <= max_x {
                x.clamp(min_x, max_x)
            } else {
                work.left
            };
            let min_y = work.top + 12;
            let max_y = work.bottom - h - 12;
            let clamped_y = if min_y <= max_y {
                y.clamp(min_y, max_y)
            } else {
                work.top
            };
            SetWindowPos(
                hwnd,
                null_mut(),
                clamped_x,
                clamped_y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Reveals the window centered on the cursor monitor, restores if minimized,
/// reliably focuses it via `AttachThreadInput`, and invalidates the DWM frame.
pub fn show_hwnd_on_cursor_monitor(hwnd_raw: isize, topmost: bool) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    position_hwnd_on_cursor_monitor(hwnd_raw);
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetWindowPos(
            hwnd,
            if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );

        let fg = GetForegroundWindow();
        let fg_tid = if !fg.is_null() {
            GetWindowThreadProcessId(fg, null_mut())
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, 0);
        }

        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_INTERNALPAINT | RDW_UPDATENOW,
        );
    }
}

pub fn hide_hwnd(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        ShowWindow(hwnd_raw as HWND, SW_HIDE);
    }
}

/// Wakes a hidden Win32/winit window by posting `WM_PAINT` so `eframe::App::update`
/// runs promptly even while `WS_VISIBLE == 0`.
pub fn wake_hidden_hwnd(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        PostMessageW(hwnd_raw as HWND, WM_PAINT, 0, 0);
    }
}

/// Lightweight background guard that wakes a hidden window only while `is_visible()`
/// is false and only on a gentle 900ms cadence (no startup black-swapping wakes).
pub fn spawn_hidden_poll_guard(
    hwnd_raw: isize,
    is_visible: impl Fn() -> bool + Send + 'static,
    is_stopped: impl Fn() -> bool + Send + 'static,
) {
    std::thread::spawn(move || {
        while !is_stopped() {
            std::thread::sleep(Duration::from_millis(900));
            if is_stopped() {
                break;
            }
            if !is_visible() {
                wake_hidden_hwnd(hwnd_raw);
            }
        }
    });
}

/// Returns `true` when `--no-tray` was passed on the command line or when `monohub`
/// is running with child-tray suppression enabled (`Local\monohub_hide_child_trays`).
pub fn should_hide_child_tray() -> bool {
    if std::env::args().any(|a| a == "--no-tray") {
        return true;
    }
    unsafe {
        let name = to_wide("Local\\monohub_hide_child_trays");
        let h = OpenMutexW(0x0010_0000, 0, name.as_ptr());
        if !h.is_null() {
            let _ = CloseHandle(h);
            true
        } else {
            false
        }
    }
}

/// Checks whether `HKCU\...\Run\<value_name>` is registered.
pub fn is_autostart_enabled(value_name: &str) -> bool {
    unsafe {
        let subkey = to_wide(RUN_REG_PATH);
        let mut hkey = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let val_name = to_wide(value_name);
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        status == 0
    }
}

/// Registers or removes `HKCU\...\Run\<value_name>` pointing to `"<current_exe>" --minimized`.
pub fn set_autostart(value_name: &str, enable: bool) -> Result<(), String> {
    let exe_cmd = if enable {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {}", e))?;
        Some(format!("\"{}\" --minimized", exe.display()))
    } else {
        None
    };

    unsafe {
        let subkey = to_wide(RUN_REG_PATH);
        let mut hkey = null_mut();
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if rc != 0 {
            return Err(format!("RegOpenKeyExW failed: {}", rc));
        }

        let val_name = to_wide(value_name);
        let res = if let Some(cmd) = exe_cmd {
            let data = to_wide(&cmd);
            let bytes_len = (data.len() * 2) as u32;
            let rc2 = RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                bytes_len,
            );
            if rc2 != 0 {
                Err(format!("RegSetValueExW failed: {}", rc2))
            } else {
                Ok(())
            }
        } else {
            let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            Ok(())
        };

        RegCloseKey(hkey);
        res
    }
}

/// Cross-process single-instance mutex + named Win32 event to wake the running instance.
pub struct SingleInstanceGuard {
    mutex: HANDLE,
    show_event: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

impl SingleInstanceGuard {
    /// Acquires the single-instance mutex. If another instance is already running,
    /// signals its show event and returns `None`.
    ///
    /// When launched with `--restarting` (by `mono_core::updater`), briefly waits
    /// up to 5 seconds for the exiting previous instance to release the mutex
    /// instead of bailing out early.
    pub fn acquire(mutex_name: &str, event_name: &str) -> Option<Self> {
        let is_restarting = std::env::args().any(|a| a == "--restarting");
        let max_attempts = if is_restarting { 50 } else { 1 };

        unsafe {
            let m_name = to_wide(mutex_name);
            let e_name = to_wide(event_name);

            let mut acquired_mutex = null_mut();
            for attempt in 0..max_attempts {
                let mutex = CreateMutexW(null(), 1, m_name.as_ptr());
                if mutex.is_null() {
                    return None;
                }
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(mutex);
                    if is_restarting && attempt + 1 < max_attempts {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let ev = OpenEventW(EVENT_MODIFY_STATE, 0, e_name.as_ptr());
                    if !ev.is_null() {
                        let _ = SetEvent(ev);
                        let _ = CloseHandle(ev);
                    }
                    return None;
                }
                acquired_mutex = mutex;
                break;
            }

            if acquired_mutex.is_null() {
                return None;
            }

            let show_event = CreateEventW(null(), 0, 0, e_name.as_ptr());
            if show_event.is_null() {
                let _ = CloseHandle(acquired_mutex);
                return None;
            }
            Some(Self {
                mutex: acquired_mutex,
                show_event,
            })
        }
    }

    pub fn wait_show_requested(&self, timeout_ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.show_event, timeout_ms) == WAIT_OBJECT_0 }
    }

    pub fn signal_waiter(&self) {
        unsafe {
            let _ = SetEvent(self.show_event);
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.show_event.is_null() {
                let _ = CloseHandle(self.show_event);
            }
            if !self.mutex.is_null() {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}
