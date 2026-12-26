//! Shared Win32 window, DWM, tray popover, autostart, and single-instance helpers
//! for the `mono` Windows utility suite.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, BOOL, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_INVALID_PARAMETER, HANDLE, HWND, LPARAM, POINT, RECT, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, RedrawWindow,
    ReleaseDC, HMONITOR, LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTONEAREST, RDW_ALLCHILDREN,
    RDW_FRAME, RDW_INTERNALPAINT, RDW_INVALIDATE, RDW_UPDATENOW,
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
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUERY_USER_NOTIFICATION_STATE, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, ChangeWindowMessageFilter, DispatchMessageW,
    EnumChildWindows, EnumWindows, GetClassNameW, GetCursorPos, GetDesktopWindow,
    GetForegroundWindow, GetMessageW, GetShellWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostMessageW,
    PostThreadMessageW, RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, ASFW_ANY, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST,
    MONITORINFOF_PRIMARY, MSG, MSGFLT_ADD, OBJID_WINDOW, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_PAINT, WM_QUIT, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW, WS_THICKFRAME,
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

/// Enables Per-Monitor DPI v2 awareness early in `main()` (safe no-op if already set).
pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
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

/// Physical pixel rectangle matching Win32 `RECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub const fn from_win32(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }

    /// Returns `true` when `self` covers `other` on all 4 sides within `tol_px`.
    pub const fn covers(self, other: RectPx, tol_px: i32) -> bool {
        self.left <= other.left + tol_px
            && self.top <= other.top + tol_px
            && self.right >= other.right - tol_px
            && self.bottom >= other.bottom - tol_px
    }
}

/// Per-Monitor DPI v2 display bounds and scale information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorBounds {
    pub hmonitor: isize,
    pub monitor: RectPx,
    pub work: RectPx,
    pub dpi: u32,
    pub is_primary: bool,
}

impl MonitorBounds {
    pub fn scale(self) -> f32 {
        (self.dpi as f32 / 96.0).clamp(0.5, 4.0)
    }

    /// True when the taskbar reserves space (`rcWork` is smaller than `rcMonitor` by >2px).
    pub fn has_visible_taskbar(self) -> bool {
        (self.work.left - self.monitor.left) > 2
            || (self.work.top - self.monitor.top) > 2
            || (self.monitor.right - self.work.right) > 2
            || (self.monitor.bottom - self.work.bottom) > 2
    }
}

/// Returns effective DPI for `hmonitor` via `GetDpiForMonitor` (Per-Monitor DPI v2).
pub fn get_dpi_for_monitor(hmonitor: isize) -> u32 {
    if hmonitor == 0 {
        return get_system_dpi();
    }
    unsafe {
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        if GetDpiForMonitor(hmonitor as HMONITOR, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
            && dpi_x >= 48
        {
            dpi_x
        } else {
            get_system_dpi()
        }
    }
}

/// Returns effective DPI for the monitor currently hosting `hwnd_raw`.
pub fn get_dpi_for_hwnd(hwnd_raw: isize) -> u32 {
    if hwnd_raw == 0 {
        return get_system_dpi();
    }
    unsafe {
        let hmon = MonitorFromWindow(hwnd_raw as HWND, MONITOR_DEFAULTTONEAREST);
        get_dpi_for_monitor(hmon as isize)
    }
}

/// Reads `MONITORINFO` + Per-Monitor DPI for `hmonitor`.
pub fn monitor_bounds_from_hmonitor(hmonitor: isize) -> Option<MonitorBounds> {
    if hmonitor == 0 {
        return None;
    }
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmonitor as HMONITOR, &mut mi) == 0 {
            return None;
        }
        Some(MonitorBounds {
            hmonitor,
            monitor: RectPx::from_win32(mi.rcMonitor),
            work: RectPx::from_win32(mi.rcWork),
            dpi: get_dpi_for_monitor(hmonitor),
            is_primary: (mi.dwFlags & MONITORINFOF_PRIMARY) != 0,
        })
    }
}

/// Returns bounds + Per-Monitor DPI of the monitor currently containing the mouse cursor.
pub fn monitor_at_cursor() -> Option<MonitorBounds> {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        monitor_bounds_from_hmonitor(hmon as isize)
    }
}

/// Returns bounds + Per-Monitor DPI of the monitor hosting `hwnd_raw`.
pub fn monitor_for_hwnd(hwnd_raw: isize) -> Option<MonitorBounds> {
    if hwnd_raw == 0 {
        return None;
    }
    unsafe {
        let hmon = MonitorFromWindow(hwnd_raw as HWND, MONITOR_DEFAULTTONEAREST);
        monitor_bounds_from_hmonitor(hmon as isize)
    }
}

/// Returns bounds + Per-Monitor DPI of the monitor hosting the current foreground window
/// (excluding shell/desktop windows).
pub fn monitor_for_foreground(ignore_hwnd: isize) -> Option<MonitorBounds> {
    let fg = capture_external_foreground(ignore_hwnd);
    if fg == 0 {
        return None;
    }
    monitor_for_hwnd(fg)
}

/// Best monitor when opening an overlay/popover from a global hotkey:
/// if the foreground window is a real fullscreen/active app window, prefers its monitor
/// when fullscreen (or cursor monitor otherwise so multi-monitor workflow stays intuitive).
pub fn active_monitor_for_hotkey(ignore_hwnd: isize) -> Option<MonitorBounds> {
    let fs = query_fullscreen_state(ignore_hwnd);
    if fs.kind != FullscreenKind::None && fs.hmonitor != 0 {
        if let Some(m) = monitor_bounds_from_hmonitor(fs.hmonitor) {
            return Some(m);
        }
    }
    monitor_at_cursor().or_else(|| monitor_for_foreground(ignore_hwnd))
}

/// Reads Win32 window class name into an UTF-8 `String`.
pub fn get_hwnd_class_name(hwnd_raw: isize) -> String {
    if hwnd_raw == 0 {
        return String::new();
    }
    unsafe {
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd_raw as HWND, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }
}

/// Returns `true` for Windows desktop, taskbar, tray overflow, and top-level shell host windows.
pub fn is_shell_or_desktop_hwnd(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return true;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        if hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
            return true;
        }
    }
    let cls = get_hwnd_class_name(hwnd_raw);
    matches!(
        cls.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "Shell_InputSwitchTopLevelWindow"
            | "Windows.UI.Core.CoreWindow"
            | "ForegroundStaging"
            | "TaskListThumbnailWnd"
    )
}

/// Captures `GetForegroundWindow()` only if it is a real external app window
/// (not `ignore_hwnd` and not Windows shell/desktop/taskbar).
pub fn capture_external_foreground(ignore_hwnd: isize) -> isize {
    let fg = get_foreground_hwnd();
    if fg == 0 || fg == ignore_hwnd || is_shell_or_desktop_hwnd(fg) {
        0
    } else {
        fg
    }
}

/// Resolves the true owning process ID of `hwnd_raw`, transparently unwrapping
/// UWP / Microsoft Store `ApplicationFrameWindow` hosts to their child `CoreWindow` PID.
pub fn resolve_real_window_pid(hwnd_raw: isize) -> Option<u32> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = hwnd_raw as HWND;
    let mut host_pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut host_pid);
    }
    if host_pid == 0 {
        return None;
    }
    if get_hwnd_class_name(hwnd_raw) == "ApplicationFrameWindow" {
        struct Search {
            host_pid: u32,
            found_pid: u32,
        }
        unsafe extern "system" fn enum_child(child: HWND, lparam: LPARAM) -> BOOL {
            let st = &mut *(lparam as *mut Search);
            let mut cpid: u32 = 0;
            GetWindowThreadProcessId(child, &mut cpid);
            if cpid != 0 && cpid != st.host_pid {
                st.found_pid = cpid;
                return 0;
            }
            1
        }
        let mut search = Search {
            host_pid,
            found_pid: 0,
        };
        unsafe {
            EnumChildWindows(hwnd, Some(enum_child), &mut search as *mut Search as LPARAM);
        }
        if search.found_pid != 0 {
            return Some(search.found_pid);
        }
    }
    Some(host_pid)
}

/// Returns visual window bounds (`DWMWA_EXTENDED_FRAME_BOUNDS` with `GetWindowRect` fallback).
pub fn window_visual_rect(hwnd_raw: isize) -> Option<RectPx> {
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let mut dwm_rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut dwm_rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        );
        if hr == 0 && (dwm_rect.right - dwm_rect.left) > 0 && (dwm_rect.bottom - dwm_rect.top) > 0 {
            return Some(RectPx::from_win32(dwm_rect));
        }
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut r) != 0 && (r.right - r.left) > 0 && (r.bottom - r.top) > 0 {
            return Some(RectPx::from_win32(r));
        }
    }
    None
}

/// Returns `true` if `hwnd_raw` is DWM-cloaked (hidden UWP suspended window or another virtual desktop).
pub fn is_hwnd_cloaked(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return true;
    }
    unsafe {
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            hwnd_raw as HWND,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        hr == 0 && cloaked != 0
    }
}

/// Classification of the active fullscreen state on Windows 11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenKind {
    None,
    /// Borderless fullscreen, Flip Model, F11 browser, or fullscreen video covering a monitor.
    Borderless,
    /// Legacy Direct3D Exclusive Fullscreen or Presentation Mode reported by Windows Shell.
    ExclusiveD3d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenState {
    pub kind: FullscreenKind,
    pub hwnd: isize,
    pub hmonitor: isize,
}

impl FullscreenState {
    pub const NONE: Self = Self {
        kind: FullscreenKind::None,
        hwnd: 0,
        hmonitor: 0,
    };

    pub const fn is_fullscreen(self) -> bool {
        !matches!(self.kind, FullscreenKind::None)
    }
}

/// Pure geometry/style check whether a candidate window rectangle is fullscreen on `mon`.
pub fn is_rect_fullscreen_on_monitor(
    rect: RectPx,
    mon: &MonitorBounds,
    style: u32,
    is_zoomed: bool,
) -> bool {
    if !rect.covers(mon.monitor, 2) {
        return false;
    }
    if mon.has_visible_taskbar() {
        // Normal maximized windows stop at `rcWork`; covering `rcMonitor` is unambiguous fullscreen.
        return true;
    }
    // Auto-hide taskbar (`rcWork == rcMonitor`): exclude standard maximized desktop windows
    // that retain both WS_CAPTION and WS_THICKFRAME.
    let has_standard_frame = (style & WS_CAPTION) == WS_CAPTION && (style & WS_THICKFRAME) != 0;
    !(is_zoomed && has_standard_frame)
}

fn is_hwnd_fullscreen_on_monitor(hwnd: HWND, mon: &MonitorBounds, ignore_hwnd: isize) -> bool {
    let raw = hwnd as isize;
    if raw == 0 || raw == ignore_hwnd || is_shell_or_desktop_hwnd(raw) {
        return false;
    }
    unsafe {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
        if is_hwnd_cloaked(raw) {
            return false;
        }
        let Some(rect) = window_visual_rect(raw) else {
            return false;
        };
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let zoomed = IsZoomed(hwnd) != 0;
        is_rect_fullscreen_on_monitor(rect, mon, style, zoomed)
    }
}

/// On-demand fullscreen detection combining `SHQueryUserNotificationState` and
/// foreground window geometry against `MONITORINFO` (excluding desktop/shell and `ignore_hwnd`).
pub fn query_fullscreen_state(ignore_hwnd: isize) -> FullscreenState {
    unsafe {
        let fg = GetForegroundWindow();
        let fg_raw = fg as isize;
        let fg_mon = if fg_raw != 0 && fg_raw != ignore_hwnd && !is_shell_or_desktop_hwnd(fg_raw) {
            monitor_for_hwnd(fg_raw)
        } else {
            None
        };

        let mut qstate: QUERY_USER_NOTIFICATION_STATE = 0;
        if SHQueryUserNotificationState(&mut qstate) == 0
            && (qstate == QUNS_RUNNING_D3D_FULL_SCREEN || qstate == QUNS_PRESENTATION_MODE)
        {
            if let Some(mon) = fg_mon {
                return FullscreenState {
                    kind: FullscreenKind::ExclusiveD3d,
                    hwnd: fg_raw,
                    hmonitor: mon.hmonitor,
                };
            }
        }

        if let Some(mon) = fg_mon {
            if is_hwnd_fullscreen_on_monitor(fg, &mon, ignore_hwnd) {
                return FullscreenState {
                    kind: FullscreenKind::Borderless,
                    hwnd: fg_raw,
                    hmonitor: mon.hmonitor,
                };
            }
        }
    }
    FullscreenState::NONE
}

/// On-demand per-monitor fullscreen detection (supports 2+ monitors even when the
/// fullscreen app/video sits on a non-focused monitor).
pub fn is_monitor_in_fullscreen(hmonitor: isize, ignore_hwnd: isize) -> bool {
    if hmonitor == 0 {
        return false;
    }
    let fs = query_fullscreen_state(ignore_hwnd);
    if fs.is_fullscreen() && fs.hmonitor == hmonitor {
        return true;
    }
    let Some(mon) = monitor_bounds_from_hmonitor(hmonitor) else {
        return false;
    };

    struct ScanCtx {
        mon: MonitorBounds,
        ignore_hwnd: isize,
        found: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut ScanCtx);
        let raw = hwnd as isize;
        if raw == ctx.ignore_hwnd || is_shell_or_desktop_hwnd(raw) {
            return 1;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW) != 0 {
            return 1;
        }
        let win_mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) as isize;
        if win_mon != ctx.mon.hmonitor {
            return 1;
        }
        if is_hwnd_fullscreen_on_monitor(hwnd, &ctx.mon, ctx.ignore_hwnd) {
            ctx.found = true;
            return 0;
        }
        1
    }

    let mut ctx = ScanCtx {
        mon,
        ignore_hwnd,
        found: false,
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut ScanCtx as LPARAM);
    }
    ctx.found
}

/// Event-driven fullscreen watcher (`SetWinEventHook` + blocking `GetMessageW`, strictly 0% idle CPU).
/// Fires `on_change(fullscreen_on_target_monitor)` only when `active` is true and fullscreen state flips.
pub struct WinEventFullscreenWatcher {
    thread_id: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
    watch_hwnd: Arc<AtomicIsize>,
    join: Option<std::thread::JoinHandle<()>>,
}

struct WatcherTls {
    active: Arc<AtomicBool>,
    watch_hwnd: Arc<AtomicIsize>,
    last_fs: Option<bool>,
    on_change: Box<dyn FnMut(bool)>,
}

thread_local! {
    static WATCHER_TLS: RefCell<Option<WatcherTls>> = const { RefCell::new(None) };
}

unsafe extern "system" fn win_event_fullscreen_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    // Fast-path filter: ignore non-window/child location noise immediately.
    if (event == EVENT_OBJECT_LOCATIONCHANGE || event == EVENT_OBJECT_DESTROY)
        && (id_object != OBJID_WINDOW || id_child != 0)
    {
        return;
    }

    WATCHER_TLS.with(|cell| {
        let Ok(mut opt) = cell.try_borrow_mut() else {
            return;
        };
        let Some(st) = opt.as_mut() else {
            return;
        };
        if !st.active.load(AtomicOrdering::Relaxed) {
            st.last_fs = None;
            return;
        }
        let target_hwnd = st.watch_hwnd.load(AtomicOrdering::Relaxed);
        if target_hwnd == 0 || hwnd as isize == target_hwnd {
            return;
        }
        if event == EVENT_OBJECT_LOCATIONCHANGE {
            // Only inspect location changes of visible top-level windows on the same monitor.
            if IsWindowVisible(hwnd) == 0 || is_shell_or_desktop_hwnd(hwnd as isize) {
                return;
            }
        }
        let Some(mon) = monitor_for_hwnd(target_hwnd) else {
            return;
        };
        let is_fs = is_monitor_in_fullscreen(mon.hmonitor, target_hwnd);
        if st.last_fs != Some(is_fs) {
            st.last_fs = Some(is_fs);
            (st.on_change)(is_fs);
        }
    });
}

impl WinEventFullscreenWatcher {
    pub fn spawn(
        watch_hwnd: isize,
        initially_active: bool,
        on_change: impl FnMut(bool) + Send + 'static,
    ) -> Self {
        let thread_id = Arc::new(AtomicU32::new(0));
        let active = Arc::new(AtomicBool::new(initially_active));
        let watch_hwnd_arc = Arc::new(AtomicIsize::new(watch_hwnd));

        let tid_bg = thread_id.clone();
        let act_bg = active.clone();
        let hwnd_bg = watch_hwnd_arc.clone();

        let join = std::thread::spawn(move || unsafe {
            tid_bg.store(GetCurrentThreadId(), AtomicOrdering::SeqCst);

            WATCHER_TLS.with(|cell| {
                *cell.borrow_mut() = Some(WatcherTls {
                    active: act_bg,
                    watch_hwnd: hwnd_bg,
                    last_fs: None,
                    on_change: Box::new(on_change),
                });
            });

            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let h1 = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(win_event_fullscreen_proc),
                0,
                0,
                flags,
            );
            let h2 = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                null_mut(),
                Some(win_event_fullscreen_proc),
                0,
                0,
                flags,
            );
            let h3 = SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                null_mut(),
                Some(win_event_fullscreen_proc),
                0,
                0,
                flags,
            );
            let h4 = SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_DESTROY,
                null_mut(),
                Some(win_event_fullscreen_proc),
                0,
                0,
                flags,
            );

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            for h in [h1, h2, h3, h4] {
                if !h.is_null() {
                    let _ = UnhookWinEvent(h);
                }
            }
            WATCHER_TLS.with(|cell| {
                *cell.borrow_mut() = None;
            });
        });

        Self {
            thread_id,
            active,
            watch_hwnd: watch_hwnd_arc,
            join: Some(join),
        }
    }

    pub fn set_active(&self, enabled: bool) {
        self.active.store(enabled, AtomicOrdering::Relaxed);
    }

    pub fn set_watch_hwnd(&self, hwnd: isize) {
        self.watch_hwnd.store(hwnd, AtomicOrdering::Relaxed);
    }
}

impl Drop for WinEventFullscreenWatcher {
    fn drop(&mut self) {
        self.active.store(false, AtomicOrdering::Relaxed);
        let tid = self.thread_id.load(AtomicOrdering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Allows `"TaskbarCreated"` broadcasts through UIPI so elevated tray utilities
/// (such as `mono.vpn` in TUN mode) recreate their tray icon after `explorer.exe` restarts.
pub fn allow_taskbar_created_message() {
    unsafe {
        let name = to_wide("TaskbarCreated");
        let msg = RegisterWindowMessageW(name.as_ptr());
        if msg != 0 {
            let _ = ChangeWindowMessageFilter(msg, MSGFLT_ADD);
        }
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
/// containing the cursor, respecting Per-Monitor DPI v2, multi-monitor layouts,
/// fullscreen bounds, and auto-hide taskbars.
pub fn position_popover_bottom_right(
    hwnd_raw: isize,
    width_logical: f32,
    height_logical: f32,
    _pixels_per_point: f32,
    margin_logical: f32,
) {
    if hwnd_raw == 0 {
        return;
    }
    let Some(mon) = monitor_at_cursor() else {
        return;
    };
    let target_scale = mon.scale();
    let w = (width_logical * target_scale).round() as i32;
    let h = (height_logical * target_scale).round() as i32;
    let margin_px = (margin_logical * target_scale).round() as i32;

    let area = if is_monitor_in_fullscreen(mon.hmonitor, hwnd_raw) {
        mon.monitor
    } else {
        mon.work
    };
    let desired_x = area.right - w - margin_px;
    let desired_y = area.bottom - h - margin_px;

    let min_x = area.left + margin_px;
    let max_x = area.right - w - margin_px;
    let x = if min_x <= max_x {
        desired_x.clamp(min_x, max_x)
    } else {
        area.left
    };

    let min_y = area.top + margin_px;
    let max_y = area.bottom - h - margin_px;
    let y = if min_y <= max_y {
        desired_y.clamp(min_y, max_y)
    } else {
        area.top
    };

    unsafe {
        SetWindowPos(
            hwnd_raw as HWND,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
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
        if fg == hwnd {
            return;
        }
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

/// Safely restores foreground focus to `prev_fg_hwnd` after hiding a popover/overlay.
/// Never attempts to restore minimized, destroyed, or Windows shell/desktop windows.
pub fn restore_foreground_hwnd(prev_fg_hwnd: isize, ignore_hwnd: isize) {
    if prev_fg_hwnd == 0 || prev_fg_hwnd == ignore_hwnd || is_shell_or_desktop_hwnd(prev_fg_hwnd) {
        return;
    }
    let target = prev_fg_hwnd as HWND;
    unsafe {
        if IsWindow(target) == 0 || IsWindowVisible(target) == 0 || IsIconic(target) != 0 {
            return;
        }
        if GetForegroundWindow() == target {
            return;
        }
        if SetForegroundWindow(target) == 0 {
            let cur_tid = GetCurrentThreadId();
            let target_tid = GetWindowThreadProcessId(target, null_mut());
            let attached =
                target_tid != 0 && target_tid != cur_tid && AttachThreadInput(cur_tid, target_tid, 1) != 0;
            let _ = SetForegroundWindow(target);
            if attached {
                let _ = AttachThreadInput(cur_tid, target_tid, 0);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowAnchor {
    Center,
    BottomRight { margin_logical: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorTarget {
    Cursor,
    ActiveOrCursor,
}

#[derive(Debug, Clone, Copy)]
pub struct RevealOptions {
    pub width_logical: f32,
    pub height_logical: f32,
    pub anchor: WindowAnchor,
    pub monitor: MonitorTarget,
    /// Always raise `HWND_TOPMOST` (e.g. pinned or tray popover).
    /// Even when `false`, temporary `HWND_TOPMOST` is automatically applied whenever
    /// the target monitor currently hosts a fullscreen window so the window never opens behind it.
    pub always_topmost: bool,
    /// Enforce `WS_EX_TOOLWINDOW` (prevents taskbar button & taskbar pop-up over borderless fullscreen).
    pub toolwindow: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RevealOutcome {
    pub prev_fg_hwnd: isize,
    pub over_fullscreen: bool,
    pub over_exclusive_d3d: bool,
    pub topmost_applied: bool,
    pub target_hmonitor: isize,
    pub focused: bool,
}

/// Unified fullscreen-aware window reveal with Per-Monitor DPI v2 placement,
/// safe post-show `HWND_TOPMOST` elevation, and non-disruptive Exclusive D3D handling.
pub fn show_window_fullscreen_aware(hwnd_raw: isize, opts: RevealOptions) -> RevealOutcome {
    if hwnd_raw == 0 {
        return RevealOutcome::default();
    }
    let hwnd = hwnd_raw as HWND;
    let prev_fg_hwnd = capture_external_foreground(hwnd_raw);
    let fs = query_fullscreen_state(hwnd_raw);

    let mon = match opts.monitor {
        MonitorTarget::ActiveOrCursor => active_monitor_for_hotkey(hwnd_raw),
        MonitorTarget::Cursor => monitor_at_cursor(),
    };

    let mut target_hmonitor = 0;
    let mut target_fs = false;

    if let Some(mon) = mon {
        target_hmonitor = mon.hmonitor;
        target_fs = (fs.is_fullscreen() && fs.hmonitor == mon.hmonitor)
            || is_monitor_in_fullscreen(mon.hmonitor, hwnd_raw);

        // Compute target physical size scaled to destination monitor's DPI so mixed-DPI moves never jump.
        let (w_px, h_px) = unsafe {
            let mut cur_r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut cur_r) != 0
                && (cur_r.right - cur_r.left) >= 200
                && (cur_r.bottom - cur_r.top) >= 200
            {
                let cur_dpi = get_dpi_for_hwnd(hwnd_raw).max(48) as f32;
                let ratio = (mon.dpi as f32) / cur_dpi;
                (
                    ((cur_r.right - cur_r.left) as f32 * ratio).round() as i32,
                    ((cur_r.bottom - cur_r.top) as f32 * ratio).round() as i32,
                )
            } else {
                let s = mon.scale();
                (
                    (opts.width_logical * s).round() as i32,
                    (opts.height_logical * s).round() as i32,
                )
            }
        };

        let area = if target_fs { mon.monitor } else { mon.work };
        let (x, y) = match opts.anchor {
            WindowAnchor::Center => {
                let pad = (12.0 * mon.scale()).round() as i32;
                let desired_x = area.left + (area.width() - w_px) / 2;
                let desired_y = area.top + (area.height() - h_px) / 2;
                let min_x = area.left + pad;
                let max_x = area.right - w_px - pad;
                let cx = if min_x <= max_x {
                    desired_x.clamp(min_x, max_x)
                } else {
                    area.left
                };
                let min_y = area.top + pad;
                let max_y = area.bottom - h_px - pad;
                let cy = if min_y <= max_y {
                    desired_y.clamp(min_y, max_y)
                } else {
                    area.top
                };
                (cx, cy)
            }
            WindowAnchor::BottomRight { margin_logical } => {
                let m = (margin_logical * mon.scale()).round() as i32;
                let desired_x = area.right - w_px - m;
                let desired_y = area.bottom - h_px - m;
                let min_x = area.left + m;
                let max_x = area.right - w_px - m;
                let cx = if min_x <= max_x {
                    desired_x.clamp(min_x, max_x)
                } else {
                    area.left
                };
                let min_y = area.top + m;
                let max_y = area.bottom - h_px - m;
                let cy = if min_y <= max_y {
                    desired_y.clamp(min_y, max_y)
                } else {
                    area.top
                };
                (cx, cy)
            }
        };

        unsafe {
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

    if opts.toolwindow {
        set_toolwindow_style(hwnd_raw);
    }

    let want_topmost = opts.always_topmost || target_fs;
    let over_exclusive_d3d =
        fs.kind == FullscreenKind::ExclusiveD3d && (target_hmonitor == 0 || fs.hmonitor == target_hmonitor);

    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }

        // Raise z-order AFTER the window is visible so it reliably lands above borderless/F11 fullscreen.
        SetWindowPos(
            hwnd,
            if want_topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );

        // Over Borderless Fullscreen / Flip Model / F11 / Desktop: acquire focus cleanly
        // (does NOT minimize Borderless/Flip windows) so mouse, keyboard, and Esc work immediately.
        // Over True Exclusive D3D Fullscreen: skip forced AttachThreadInput to avoid abrupt Alt+Tab minimize.
        if !over_exclusive_d3d {
            prepare_foreground_focus(hwnd_raw);
            if want_topmost {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }

        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_INTERNALPAINT | RDW_UPDATENOW,
        );
    }

    RevealOutcome {
        prev_fg_hwnd,
        over_fullscreen: target_fs,
        over_exclusive_d3d,
        topmost_applied: want_topmost,
        target_hmonitor,
        focused: get_foreground_hwnd() == hwnd_raw,
    }
}

/// Hides `hwnd_raw`, optionally drops temporary `HWND_TOPMOST`, and restores focus to `prev_fg_hwnd`.
pub fn hide_window_and_restore_focus(hwnd_raw: isize, prev_fg_hwnd: isize, drop_topmost: bool) {
    if hwnd_raw == 0 {
        return;
    }
    if drop_topmost {
        set_hwnd_topmost(hwnd_raw, false);
    }
    hide_hwnd(hwnd_raw);
    restore_foreground_hwnd(prev_fg_hwnd, hwnd_raw);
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

/// Centers the window on the monitor currently containing the cursor, scaling physical size
/// across mixed-DPI monitors so there is no off-center jump on `WM_DPICHANGED`.
pub fn position_hwnd_on_cursor_monitor(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let Some(mon) = monitor_at_cursor() else {
        return;
    };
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
        let cur_dpi = get_dpi_for_hwnd(hwnd_raw).max(48) as f32;
        let ratio = (mon.dpi as f32) / cur_dpi;
        let w = (((rect.right - rect.left).max(320)) as f32 * ratio).round() as i32;
        let h = (((rect.bottom - rect.top).max(240)) as f32 * ratio).round() as i32;
        let area = if is_monitor_in_fullscreen(mon.hmonitor, hwnd_raw) {
            mon.monitor
        } else {
            mon.work
        };
        let pad = (12.0 * mon.scale()).round() as i32;
        let x = area.left + (area.width() - w) / 2;
        let y = area.top + (area.height() - h) / 2;
        let min_x = area.left + pad;
        let max_x = area.right - w - pad;
        let clamped_x = if min_x <= max_x {
            x.clamp(min_x, max_x)
        } else {
            area.left
        };
        let min_y = area.top + pad;
        let max_y = area.bottom - h - pad;
        let clamped_y = if min_y <= max_y {
            y.clamp(min_y, max_y)
        } else {
            area.top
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

/// Reveals the window centered on the cursor/active monitor, raising temporary `HWND_TOPMOST`
/// when over a fullscreen monitor, avoiding abrupt Exclusive D3D minimize, and invalidating DWM.
pub fn show_hwnd_on_cursor_monitor(hwnd_raw: isize, topmost: bool) {
    let _ = show_window_fullscreen_aware(
        hwnd_raw,
        RevealOptions {
            width_logical: 640.0,
            height_logical: 480.0,
            anchor: WindowAnchor::Center,
            monitor: MonitorTarget::Cursor,
            always_topmost: topmost,
            toolwindow: false,
        },
    );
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

/// Deprecated no-op kept for API compatibility.
/// Previously posted `WM_PAINT` every 900ms while hidden, which triggered background
/// OpenGL `glClear` + `SwapBuffers` wakes. All wake paths now call `wake_hidden_hwnd`
/// strictly on demand (0% CPU/GPU in idle).
pub fn spawn_hidden_poll_guard(
    _hwnd_raw: isize,
    _is_visible: impl Fn() -> bool + Send + 'static,
    _is_stopped: impl Fn() -> bool + Send + 'static,
) {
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
/// Uses permissive SDDL (so cross-integrity launches can signal safely) and an internal
/// `stop_event` so background waiters block with `INFINITE` (0 wakeups/sec in idle).
pub struct SingleInstanceGuard {
    mutex: HANDLE,
    show_event: HANDLE,
    stop_event: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

impl SingleInstanceGuard {
    /// Acquires the single-instance mutex. If another instance is already running,
    /// hands off foreground rights, signals its show event, and returns `None`.
    pub fn acquire(mutex_name: &str, event_name: &str) -> Option<Self> {
        let is_restarting = std::env::args().any(|a| a == "--restarting");
        let max_attempts = if is_restarting { 50 } else { 1 };
        let sddl_w = to_wide("D:(A;;GA;;;AU)S:(ML;;NW;;;LW)");

        unsafe {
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

            let m_name = to_wide(mutex_name);
            let e_name = to_wide(event_name);

            // Create/open show_event BEFORE acquiring mutex so concurrent cold starts
            // (e.g. Explorer multi-file select) never observe mutex-exists without event-exists.
            let show_event = CreateEventW(sa_ptr, 0, 0, e_name.as_ptr());

            let mut acquired_mutex = null_mut();
            for attempt in 0..max_attempts {
                let mutex = CreateMutexW(sa_ptr, 1, m_name.as_ptr());
                let err = GetLastError();
                if mutex.is_null() {
                    if err == ERROR_ACCESS_DENIED {
                        if is_restarting && attempt + 1 < max_attempts {
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                        let _ = AllowSetForegroundWindow(ASFW_ANY);
                        let ev = if !show_event.is_null() {
                            show_event
                        } else {
                            OpenEventW(EVENT_MODIFY_STATE, 0, e_name.as_ptr())
                        };
                        if !ev.is_null() {
                            let _ = SetEvent(ev);
                            if ev != show_event {
                                let _ = CloseHandle(ev);
                            }
                        }
                    }
                    if !show_event.is_null() {
                        let _ = CloseHandle(show_event);
                    }
                    if has_sd && !sd.is_null() {
                        LocalFree(sd as _);
                    }
                    return None;
                }
                if err == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(mutex);
                    if is_restarting && attempt + 1 < max_attempts {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let ev = if !show_event.is_null() {
                        show_event
                    } else {
                        OpenEventW(EVENT_MODIFY_STATE, 0, e_name.as_ptr())
                    };
                    if !ev.is_null() {
                        let _ = SetEvent(ev);
                        if ev != show_event {
                            let _ = CloseHandle(ev);
                        }
                    }
                    if !show_event.is_null() {
                        let _ = CloseHandle(show_event);
                    }
                    if has_sd && !sd.is_null() {
                        LocalFree(sd as _);
                    }
                    return None;
                }
                acquired_mutex = mutex;
                break;
            }

            if has_sd && !sd.is_null() {
                LocalFree(sd as _);
            }

            if acquired_mutex.is_null() || show_event.is_null() {
                if !acquired_mutex.is_null() {
                    let _ = CloseHandle(acquired_mutex);
                }
                if !show_event.is_null() {
                    let _ = CloseHandle(show_event);
                }
                return None;
            }

            let stop_event = CreateEventW(null(), 1, 0, null());
            if stop_event.is_null() {
                let _ = CloseHandle(show_event);
                let _ = CloseHandle(acquired_mutex);
                return None;
            }
            Some(Self {
                mutex: acquired_mutex,
                show_event,
                stop_event,
            })
        }
    }

    /// Blocks indefinitely (0% CPU, 0 wakeups/sec) until either a second instance
    /// requests show (returns `true`) or `signal_waiter()` stops the waiter (`false`).
    pub fn wait_show_until_stopped(&self) -> bool {
        let handles = [self.show_event, self.stop_event];
        unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) == WAIT_OBJECT_0 }
    }

    pub fn wait_show_requested(&self, timeout_ms: u32) -> bool {
        let handles = [self.show_event, self.stop_event];
        unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) == WAIT_OBJECT_0 }
    }

    pub fn signal_waiter(&self) {
        unsafe {
            let _ = SetEvent(self.stop_event);
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.stop_event.is_null() {
                let _ = SetEvent(self.stop_event);
                let _ = CloseHandle(self.stop_event);
            }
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

    #[test]
    fn fullscreen_geometry_distinguishes_maximized_vs_borderless() {
        let mon_with_bar = MonitorBounds {
            hmonitor: 1,
            monitor: RectPx { left: 0, top: 0, right: 1920, bottom: 1080 },
            work: RectPx { left: 0, top: 0, right: 1920, bottom: 1032 },
            dpi: 96,
            is_primary: true,
        };
        // Maximized window stops at work area -> NOT fullscreen
        assert!(!is_rect_fullscreen_on_monitor(
            mon_with_bar.work,
            &mon_with_bar,
            WS_CAPTION | WS_THICKFRAME,
            true,
        ));
        // Borderless / F11 covers full monitor -> fullscreen
        assert!(is_rect_fullscreen_on_monitor(
            mon_with_bar.monitor,
            &mon_with_bar,
            0,
            false,
        ));

        // Auto-hide taskbar (`work == monitor`)
        let mon_autohide = MonitorBounds {
            work: mon_with_bar.monitor,
            ..mon_with_bar
        };
        // Normal maximized window with caption+thickframe -> NOT fullscreen
        assert!(!is_rect_fullscreen_on_monitor(
            mon_autohide.monitor,
            &mon_autohide,
            WS_CAPTION | WS_THICKFRAME,
            true,
        ));
        // Borderless / F11 (no thickframe) -> fullscreen
        assert!(is_rect_fullscreen_on_monitor(
            mon_autohide.monitor,
            &mon_autohide,
            0,
            true,
        ));
    }
}
