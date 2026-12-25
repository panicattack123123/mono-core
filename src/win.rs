//! Shared Win32 window, DWM, tray popover, autostart, and single-instance helpers
//! for the `mono` Windows utility suite.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_INVALID_PARAMETER, HANDLE, HWND, POINT, RECT, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromPoint, RedrawWindow, ReleaseDC, LOGPIXELSX,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, RDW_ALLCHILDREN, RDW_FRAME, RDW_INTERNALPAINT,
    RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateEventW, CreateMutexW, GetCurrentThreadId, GetExitCodeProcess,
    OpenEventW, OpenMutexW, OpenProcess, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, ASFW_ANY,
    GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_PAINT, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

const RUN_REG_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Converts `(r, g, b)` to Win32 `COLORREF` (`0x00BBGGRR`).
pub const fn rgb_to_colorref(r: u8, g: u8, b: u8) -> u32 {
    ((b as u32) << 16) | ((g as u32) << 8) | (r as u32)
}

/// Safely truncates UTF-8 text to at most `max_chars` Unicode scalar values,
/// appending `…` when truncated. Never panics on multi-byte Cyrillic or emoji.
pub fn truncate_utf8(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = s.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        match chars.next() {
            Some(c) => out.push(c),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

/// Atomically writes `data` to `path` via a sibling temp file + Win32 `MoveFileExW`
/// (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`) so crashes or power loss
/// never leave a truncated or zero-byte config file.
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let seq = TMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| OsStr::new("mono_tmp").to_os_string());
    tmp_name.push(format!(".tmp.{}.{}", std::process::id(), seq));
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    let src_w: Vec<u16> = tmp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// RAII Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
/// Any child process (`sing-box`, `ffmpeg`, etc.) assigned to this job is guaranteed
/// to be terminated by the Windows kernel if the parent exits, cancels, or crashes.
pub struct ChildProcessJob {
    handle: HANDLE,
}

unsafe impl Send for ChildProcessJob {}
unsafe impl Sync for ChildProcessJob {}

impl ChildProcessJob {
    pub fn new() -> Option<Self> {
        unsafe {
            let job = CreateJobObjectW(null(), null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                let _ = CloseHandle(job);
                return None;
            }
            Some(Self { handle: job })
        }
    }

    pub fn assign_pid(&self, pid: u32) -> bool {
        unsafe {
            let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if proc.is_null() {
                return false;
            }
            let ok = AssignProcessToJobObject(self.handle, proc) != 0;
            let _ = CloseHandle(proc);
            ok
        }
    }
}

impl Drop for ChildProcessJob {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Returns the primary display system DPI (typically 96, 120, 144, or 192).
pub fn get_system_dpi() -> u32 {
    unsafe {
        let hdc = GetDC(null_mut());
        if hdc.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX as i32);
        ReleaseDC(null_mut(), hdc);
        if dpi > 0 { dpi as u32 } else { 96 }
    }
}

/// Applies Windows 11 DWM rounded corners (`DWMWCP_ROUND` 8px), dark/light immersive mode,
/// and exact theme border color (`0x00BBGGRR`).
pub fn apply_dwm_style_for_theme(hwnd_raw: isize, is_dark: bool, border_colorref: u32) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let dark: u32 = if is_dark { 1 } else { 0 };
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
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_colorref as *const u32 as *const _,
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

/// Legacy helper applying Neutral Studio Dark DWM styling (`#2B2B2B` border).
pub fn apply_dwm_style(hwnd_raw: isize) {
    apply_dwm_style_for_theme(hwnd_raw, true, rgb_to_colorref(0x2B, 0x2B, 0x2B));
}

/// Configures `WS_EX_TOOLWINDOW` (and clears `WS_EX_APPWINDOW`) so tray popovers
/// stay hidden from `Alt+Tab` and the Windows taskbar.
pub fn set_toolwindow_style(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        if new_ex != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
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
}

/// Positions a tray popover near the bottom-right corner of the monitor work area
/// containing the cursor, respecting DPI (`pixels_per_point`), multi-monitor layouts,
/// and auto-hide taskbars (`rcWork`).
pub fn position_popover_bottom_right(
    hwnd_raw: isize,
    width_logical: f32,
    height_logical: f32,
    pixels_per_point: f32,
    margin_logical: f32,
) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.25 {
        pixels_per_point
    } else {
        (get_system_dpi() as f32) / 96.0
    };

    unsafe {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let (w, h) = if GetWindowRect(hwnd, &mut rect) != 0
            && (rect.right - rect.left) >= 200
            && (rect.bottom - rect.top) >= 200
        {
            (rect.right - rect.left, rect.bottom - rect.top)
        } else {
            (
                (width_logical * ppp).round() as i32,
                (height_logical * ppp).round() as i32,
            )
        };

        let margin_px = (margin_logical * ppp).round() as i32;

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            let work = mi.rcWork;
            let desired_x = work.right - w - margin_px;
            let desired_y = work.bottom - h - margin_px;

            let min_x = work.left + margin_px;
            let max_x = work.right - w - margin_px;
            let x = if min_x <= max_x {
                desired_x.clamp(min_x, max_x)
            } else {
                work.left
            };

            let min_y = work.top + margin_px;
            let max_y = work.bottom - h - margin_px;
            let y = if min_y <= max_y {
                desired_y.clamp(min_y, max_y)
            } else {
                work.top
            };

            SetWindowPos(
                hwnd,
                null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Ensures Windows grants foreground focus to `hwnd` when opening a tray popover,
/// so focus-loss auto-hide and `Esc` work immediately.
pub fn prepare_foreground_focus(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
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

        prepare_foreground_focus(hwnd_raw);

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

/// Canonical named Win32 Event used by `monohub` to request a graceful shutdown
/// of a specific running `mono` child PID (without `WM_CLOSE` hide-to-tray or blind kill).
pub fn shutdown_event_name_for_pid(pid: u32) -> String {
    format!("Local\\mono_shutdown_pid_{}", pid)
}

/// Background 0%-CPU listener for `Local\mono_shutdown_pid_<current_pid>`.
/// Uses a permissive SDDL (`AU` + Low Mandatory Label) so even a Medium-integrity
/// `monohub` can gracefully ask an elevated child (such as `mono.vpn` in TUN mode) to exit.
pub struct GracefulShutdownListener {
    stop_event: HANDLE,
    join: Option<std::thread::JoinHandle<()>>,
}

unsafe impl Send for GracefulShutdownListener {}
unsafe impl Sync for GracefulShutdownListener {}

impl GracefulShutdownListener {
    pub fn spawn(on_shutdown: impl FnOnce() + Send + 'static) -> Option<Self> {
        let ev_name = to_wide(&shutdown_event_name_for_pid(std::process::id()));
        let sddl_w = to_wide("D:(A;;GA;;;AU)S:(ML;;NW;;;LW)");

        let (shutdown_raw, stop_raw) = unsafe {
            let mut sd: *mut core::ffi::c_void = null_mut();
            let has_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            ) != 0;

            let mut sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let sa_ptr = if has_sd { &mut sa as *mut _ } else { null_mut() };
            let shutdown_ev = CreateEventW(sa_ptr, 1, 0, ev_name.as_ptr());
            if has_sd && !sd.is_null() {
                LocalFree(sd as _);
            }
            if shutdown_ev.is_null() {
                return None;
            }

            let stop_ev = CreateEventW(null(), 1, 0, null());
            if stop_ev.is_null() {
                let _ = CloseHandle(shutdown_ev);
                return None;
            }
            (shutdown_ev as usize, stop_ev as usize)
        };

        let join = std::thread::spawn(move || {
            let handles = [shutdown_raw as HANDLE, stop_raw as HANDLE];
            let res = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            unsafe {
                let _ = CloseHandle(shutdown_raw as HANDLE);
            }
            if res == WAIT_OBJECT_0 {
                on_shutdown();
            }
        });

        Some(Self {
            stop_event: stop_raw as HANDLE,
            join: Some(join),
        })
    }
}

impl Drop for GracefulShutdownListener {
    fn drop(&mut self) {
        unsafe {
            if !self.stop_event.is_null() {
                let _ = SetEvent(self.stop_event);
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        unsafe {
            if !self.stop_event.is_null() {
                let _ = CloseHandle(self.stop_event);
                self.stop_event = null_mut();
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownResult {
    ExitedGracefully,
    AlreadyExited,
    NotSupportedOrAccessDenied,
    TimedOut,
}

/// Waits up to `timeout_ms` for `pid` to exit. Works even across integrity levels
/// (Medium -> High) by falling back to `PROCESS_QUERY_LIMITED_INFORMATION`.
pub fn wait_for_pid_exit(pid: u32, timeout_ms: u32) -> bool {
    if pid == 0 {
        return true;
    }
    unsafe {
        let h_sync = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h_sync.is_null() {
            let w = WaitForSingleObject(h_sync, timeout_ms);
            let _ = CloseHandle(h_sync);
            return w == WAIT_OBJECT_0;
        }
        if GetLastError() == ERROR_INVALID_PARAMETER {
            return true;
        }

        // Cross-integrity fallback (e.g. elevated monovpn)
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let h_q = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h_q.is_null() {
                return GetLastError() == ERROR_INVALID_PARAMETER;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h_q, &mut code);
            let _ = CloseHandle(h_q);
            if ok != 0 && code != STILL_ACTIVE as u32 {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Signals `Local\mono_shutdown_pid_<pid>` and waits up to `timeout_ms` for clean exit.
/// Never blindly terminates the process if the signal is unsupported or times out.
pub fn request_graceful_shutdown_pid(pid: u32, timeout_ms: u32) -> ShutdownResult {
    if pid == 0 {
        return ShutdownResult::AlreadyExited;
    }
    unsafe {
        let h_check = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h_check.is_null() {
            let err = GetLastError();
            if err == ERROR_INVALID_PARAMETER {
                return ShutdownResult::AlreadyExited;
            }
            if err != ERROR_ACCESS_DENIED {
                return ShutdownResult::NotSupportedOrAccessDenied;
            }
        } else {
            let mut code: u32 = 0;
            let exited = GetExitCodeProcess(h_check, &mut code) != 0 && code != STILL_ACTIVE as u32;
            let _ = CloseHandle(h_check);
            if exited {
                return ShutdownResult::AlreadyExited;
            }
        }

        let name = to_wide(&shutdown_event_name_for_pid(pid));
        let ev = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if ev.is_null() {
            return ShutdownResult::NotSupportedOrAccessDenied;
        }
        let set_ok = SetEvent(ev) != 0;
        let _ = CloseHandle(ev);
        if !set_ok {
            return ShutdownResult::NotSupportedOrAccessDenied;
        }
    }

    if wait_for_pid_exit(pid, timeout_ms) {
        ShutdownResult::ExitedGracefully
    } else {
        ShutdownResult::TimedOut
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_to_colorref_uses_bgr_order() {
        assert_eq!(rgb_to_colorref(0x12, 0x34, 0x56), 0x0056_3412);
        assert_eq!(rgb_to_colorref(0x2B, 0x2B, 0x2B), 0x002B_2B2B);
        assert_eq!(rgb_to_colorref(0xDC, 0xDC, 0xDC), 0x00DC_DCDC);
    }

    #[test]
    fn truncate_utf8_handles_cyrillic_and_emoji_safely() {
        assert_eq!(truncate_utf8("Привет мир", 6), "Приве…");
        assert_eq!(truncate_utf8("🔥🚀✨", 2), "🔥…");
        assert_eq!(truncate_utf8("ok", 5), "ok");
        assert_eq!(truncate_utf8("тест", 0), "");
    }

    #[test]
    fn atomic_write_replaces_existing_file_cleanly() {
        let dir = std::env::temp_dir().join(format!("mono_atomic_test_{}", std::process::id()));
        let file = dir.join("cfg.json");
        atomic_write(&file, b"{\"v\":1}").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"v\":1}");
        atomic_write(&file, b"{\"v\":2}").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"v\":2}");
        let _ = fs::remove_dir_all(&dir);
    }
}
