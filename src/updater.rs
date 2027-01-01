//! Unified In-App Auto-Updater for the `mono` Windows 11 utility suite.
//!
//! Features:
//! - Background & manual checks via native Win32 WinINet (HTTPS-only in production).
//! - Supports both GitHub Releases API (`releases/latest`, including GitHub's native
//!   `assets[].digest` SHA-256 field) and custom JSON manifests.
//! - SemVer comparison (including letter suffixes such as `0.4.0c` < `0.4.1`).
//! - Streaming background downloads with byte progress, speed (B/s), cancel & cleanup.
//! - Disk free-space check (`GetDiskFreeSpaceExW`), PE `MZ` header & SHA-256 verification.
//! - Safe atomic in-place `.exe` self-replacement with UAC (`runas`) fallback for
//!   protected directories, automatic rollback on error, and startup `.old` cleanup.
//! - Persistent 24h "Later" snooze, `[mandatory]` support, file logging, and Dev Mode
//!   env flags (`MONO_UPDATER_DISABLE=1`, `MONO_UPDATER_MOCK_JSON=<path>`).

use std::cmp::Ordering;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Networking::WinInet::{
    HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetQueryOptionW,
    InternetReadFile, InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
    HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_RELOAD,
    INTERNET_FLAG_SECURE, INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
    INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT, INTERNET_OPTION_URL,
};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

/// RAII wrapper around WinINet `HINTERNET` handles so early returns never leak handles.
struct InternetHandle(*mut core::ffi::c_void);

impl InternetHandle {
    fn new(raw: *mut core::ffi::c_void) -> Option<Self> {
        if raw.is_null() { None } else { Some(Self(raw)) }
    }

    fn as_ptr(&self) -> *mut core::ffi::c_void {
        self.0
    }
}

impl Drop for InternetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                InternetCloseHandle(self.0);
            }
        }
    }
}

unsafe fn configure_wininet_timeouts(h_inet: *mut core::ffi::c_void, recv_ms: u32) {
    let connect_ms: u32 = 10_000;
    let send_ms: u32 = 15_000;
    let _ = InternetSetOptionW(
        h_inet,
        INTERNET_OPTION_CONNECT_TIMEOUT,
        &connect_ms as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
    let _ = InternetSetOptionW(
        h_inet,
        INTERNET_OPTION_SEND_TIMEOUT,
        &send_ms as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
    let _ = InternetSetOptionW(
        h_inet,
        INTERNET_OPTION_RECEIVE_TIMEOUT,
        &recv_ms as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
}

unsafe fn verify_final_https_url(h_url: *mut core::ffi::c_void) -> Result<(), UpdateError> {
    let mut buf = vec![0u16; 2048];
    let mut byte_len = (buf.len() * 2) as u32;
    if InternetQueryOptionW(
        h_url,
        INTERNET_OPTION_URL,
        buf.as_mut_ptr() as *mut _,
        &mut byte_len,
    ) != 0
    {
        let chars = (byte_len as usize / 2).min(buf.len());
        let final_url = String::from_utf16_lossy(&buf[..chars])
            .trim_end_matches('\0')
            .to_string();
        if !final_url.is_empty() && !final_url.starts_with("https://") {
            return Err(UpdateError::new(
                UpdateErrorKind::Other,
                format!("Blocked non-HTTPS redirect target: {}", final_url),
            ));
        }
    }
    Ok(())
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MIN_PROD_EXE_BYTES: u64 = 512 * 1024; // 512 KB sanity floor for real Windows PE binaries
const MIN_MOCK_EXE_BYTES: u64 = 16; // allow tiny PE stubs when testing with MONO_UPDATER_MOCK_JSON
const SNOOZE_DURATION_SECS: u64 = 24 * 3600;
const MAX_LOG_BYTES: u64 = 256 * 1024;
const DISK_HEADROOM_BYTES: u64 = 16 * 1024 * 1024;

fn to_wide_local(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    pub app_id: String,
    pub repo: String,
    pub asset_name: String,
    pub current_version: String,
    pub check_interval: Duration,
    /// Optional custom JSON manifest URL (must be `https://`).
    /// When `None`, queries GitHub Releases API `https://api.github.com/repos/<repo>/releases/latest`.
    pub manifest_url: Option<String>,
}

impl UpdaterConfig {
    pub fn for_github(repo: impl Into<String>, current_version: impl Into<String>) -> Self {
        let repo_s = repo.into();
        let app_id = repo_s
            .split('/')
            .next_back()
            .filter(|s| !s.is_empty())
            .unwrap_or("mono")
            .to_string();
        let asset_name = format!("{}.exe", app_id);
        Self {
            app_id,
            repo: repo_s,
            asset_name,
            current_version: current_version.into(),
            check_interval: Duration::from_secs(6 * 3600),
            manifest_url: None,
        }
    }

    pub fn with_check_interval(mut self, interval: Duration) -> Self {
        self.check_interval = interval.max(Duration::from_secs(60));
        self
    }

    pub fn with_manifest_url(mut self, url: impl Into<String>) -> Self {
        self.manifest_url = Some(url.into());
        self
    }

    pub fn with_asset_name(mut self, asset_name: impl Into<String>) -> Self {
        self.asset_name = asset_name.into();
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct UpdateInfo {
    pub latest_tag: String,
    pub release_url: String,
    pub is_newer: bool,
    pub changelog: String,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub size: u64,
    pub mandatory: bool,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorKind {
    OfflineOrUnreachable,
    DownloadInterrupted,
    InsufficientDiskSpace,
    ChecksumMismatch,
    PermissionDenied,
    InvalidBinary,
    Other,
}

#[derive(Debug, Clone)]
pub struct UpdateError {
    pub kind: UpdateErrorKind,
    pub detail: String,
}

impl UpdateError {
    pub fn new(kind: UpdateErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn user_message(&self, is_ru: bool) -> String {
        match self.kind {
            UpdateErrorKind::OfflineOrUnreachable => {
                if is_ru {
                    "Не удалось подключиться к серверу обновлений. Проверьте интернет.".into()
                } else {
                    "Could not reach update server. Check your internet connection.".into()
                }
            }
            UpdateErrorKind::DownloadInterrupted => {
                if is_ru {
                    "Загрузка прервалась из-за обрыва соединения.".into()
                } else {
                    "Download was interrupted due to a connection error.".into()
                }
            }
            UpdateErrorKind::InsufficientDiskSpace => {
                if is_ru {
                    "Недостаточно свободного места на диске для обновления.".into()
                } else {
                    "Not enough free disk space to download the update.".into()
                }
            }
            UpdateErrorKind::ChecksumMismatch => {
                if is_ru {
                    "Файл повреждён или не прошёл проверку SHA-256. Установка заблокирована.".into()
                } else {
                    "SHA-256 verification failed — downloaded file may be corrupted. Install blocked.".into()
                }
            }
            UpdateErrorKind::PermissionDenied => {
                if is_ru {
                    "Нет прав на перезапись файла в этой папке (требуется UAC).".into()
                } else {
                    "Insufficient permissions to replace the executable (UAC required).".into()
                }
            }
            UpdateErrorKind::InvalidBinary => {
                if is_ru {
                    "Скачанный файл не является корректным Windows-приложением.".into()
                } else {
                    "Downloaded file is not a valid Windows executable.".into()
                }
            }
            UpdateErrorKind::Other => {
                if is_ru {
                    "Не удалось завершить обновление. Попробуйте снова или скачайте вручную.".into()
                } else {
                    "Update failed. Please retry or download manually.".into()
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub enum UpdatePhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading {
        downloaded: u64,
        total: u64,
        speed_bps: f64,
    },
    Verifying,
    ReadyToRestart {
        staged_path: PathBuf,
        needs_uac: bool,
        verified_sha256: bool,
    },
    Applying,
    Error(UpdateError),
}

#[derive(Debug, Clone, Default)]
pub struct UpdateState {
    // Legacy fields preserved for full backwards compatibility
    pub checking: bool,
    pub info: Option<UpdateInfo>,
    pub checked_once: bool,
    pub last_error: Option<String>,

    // Rich in-app updater state
    pub phase: UpdatePhase,
    pub modal_open: bool,
    pub snoozed_until: Option<u64>,
    pub snoozed_tag: Option<String>,
    pub last_check_manual: bool,
    pub disabled_by_env: bool,
    pub mock_mode: bool,
}

impl UpdateState {
    /// Returns `true` when the user clicked "Later" for the current `latest_tag`
    /// within the last 24 hours (ignored for mandatory updates).
    pub fn is_snoozed(&self) -> bool {
        let Some(ref info) = self.info else {
            return false;
        };
        if info.mandatory {
            return false;
        }
        if self.snoozed_tag.as_deref() != Some(info.latest_tag.as_str()) {
            return false;
        }
        self.snoozed_until
            .map(|until| unix_now_secs() < until)
            .unwrap_or(false)
    }

    pub fn has_actionable_update(&self) -> bool {
        self.info.as_ref().map(|i| i.is_newer).unwrap_or(false)
    }
}

pub struct UpdaterHandle {
    pub state: Arc<Mutex<UpdateState>>,
    cfg: Arc<UpdaterConfig>,
    user_agent: String,
    trigger: Arc<AtomicBool>,
    cancel_download: Arc<AtomicBool>,
    wake_signal: Arc<(Mutex<bool>, Condvar)>,
    on_update: Arc<dyn Fn() + Send + Sync>,
    // Legacy static-str friendly copies
    repo_str: String,
    current_version_str: String,
}

impl UpdaterHandle {
    /// Backwards-compatible constructor used across existing `mono` suite apps.
    pub fn spawn(
        repo: &'static str,
        current_version: &'static str,
        enabled_fn: impl Fn() -> bool + Send + 'static,
        stop_fn: impl Fn() -> bool + Send + 'static,
        on_update: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::spawn_with_config(
            UpdaterConfig::for_github(repo, current_version),
            enabled_fn,
            stop_fn,
            on_update,
        )
    }

    /// Full configurable constructor for the in-app auto-updater.
    pub fn spawn_with_config(
        cfg: UpdaterConfig,
        enabled_fn: impl Fn() -> bool + Send + 'static,
        stop_fn: impl Fn() -> bool + Send + 'static,
        on_update: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let disabled_by_env = std::env::var("MONO_UPDATER_DISABLE")
            .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
            .unwrap_or(false);
        let mock_mode = std::env::var("MONO_UPDATER_MOCK_JSON")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);

        let (snoozed_tag, snoozed_until) = load_snooze_state(&cfg.app_id);

        let initial_state = UpdateState {
            disabled_by_env,
            mock_mode,
            snoozed_tag,
            snoozed_until,
            ..Default::default()
        };

        let state = Arc::new(Mutex::new(initial_state));
        let trigger = Arc::new(AtomicBool::new(false));
        let cancel_download = Arc::new(AtomicBool::new(false));
        let wake_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let user_agent = format!("{}/{}", cfg.app_id, cfg.current_version);
        let on_update_arc: Arc<dyn Fn() + Send + Sync> = Arc::new(on_update);
        let cfg_arc = Arc::new(cfg);

        log_line(
            &cfg_arc.app_id,
            &format!(
                "Updater initialized (current={}, repo={}, disabled={}, mock={})",
                cfg_arc.current_version, cfg_arc.repo, disabled_by_env, mock_mode
            ),
        );

        if !disabled_by_env {
            let st = state.clone();
            let trig = trigger.clone();
            let wake = wake_signal.clone();
            let ua = user_agent.clone();
            let cfg_bg = cfg_arc.clone();
            let notify = on_update_arc.clone();

            std::thread::spawn(move || {
                let wait_interruptible = |dur: Duration| {
                    let (lock, cvar) = &*wake;
                    if let Ok(mut woken) = lock.lock() {
                        if !*woken && !stop_fn() && !trig.load(AtomicOrdering::Relaxed) {
                            let (guard, _) = cvar.wait_timeout(woken, dur).unwrap_or_else(|e| e.into_inner());
                            woken = guard;
                        }
                        *woken = false;
                    }
                };

                // Brief startup delay so startup stays instant and zero-network if closed quickly.
                let startup_delay = if mock_mode {
                    Duration::from_millis(500)
                } else {
                    Duration::from_secs(4)
                };
                if !stop_fn() && !trig.load(AtomicOrdering::Relaxed) {
                    wait_interruptible(startup_delay);
                }

                let mut last_auto_check: Option<Instant> = None;

                while !stop_fn() {
                    let manual = trig.swap(false, AtomicOrdering::Relaxed);
                    let auto_due = enabled_fn()
                        && last_auto_check
                            .map(|t| t.elapsed() >= cfg_bg.check_interval)
                            .unwrap_or(true);

                    if manual || auto_due {
                        // Do not clobber an active download or ready-to-restart update
                        let busy_installing = st
                            .lock()
                            .map(|g| {
                                matches!(
                                    g.phase,
                                    UpdatePhase::Downloading { .. }
                                        | UpdatePhase::Verifying
                                        | UpdatePhase::ReadyToRestart { .. }
                                        | UpdatePhase::Applying
                                )
                            })
                            .unwrap_or(false);

                        if !busy_installing {
                            if let Ok(mut g) = st.lock() {
                                g.checking = true;
                                g.last_error = None;
                                g.last_check_manual = manual;
                                g.phase = UpdatePhase::Checking;
                            }
                            notify();

                            log_line(
                                &cfg_bg.app_id,
                                &format!(
                                    "Checking for updates (manual={}, interval={}s)",
                                    manual,
                                    cfg_bg.check_interval.as_secs()
                                ),
                            );

                            match fetch_update_info(&cfg_bg, &ua) {
                                Ok(info) => {
                                    log_line(
                                        &cfg_bg.app_id,
                                        &format!(
                                            "Check ok: latest={} current={} newer={} mandatory={} sha256={}",
                                            info.latest_tag,
                                            cfg_bg.current_version,
                                            info.is_newer,
                                            info.mandatory,
                                            info.sha256.as_deref().unwrap_or("none")
                                        ),
                                    );
                                    if let Ok(mut g) = st.lock() {
                                        g.checking = false;
                                        g.checked_once = true;
                                        g.last_error = None;
                                        let is_newer = info.is_newer;
                                        let mandatory = info.mandatory;
                                        g.info = Some(info);
                                        if is_newer {
                                            g.phase = UpdatePhase::Available;
                                            if mandatory || manual {
                                                g.modal_open = true;
                                            }
                                        } else {
                                            g.phase = UpdatePhase::UpToDate;
                                        }
                                    }
                                }
                                Err(err) => {
                                    log_line(
                                        &cfg_bg.app_id,
                                        &format!("Check failed ({:?}): {}", err.kind, err.detail),
                                    );
                                    if let Ok(mut g) = st.lock() {
                                        g.checking = false;
                                        g.checked_once = true;
                                        g.last_error = Some(err.detail.clone());
                                        // Silent on background check; surface error only on manual check
                                        if manual {
                                            g.phase = UpdatePhase::Error(err);
                                            g.modal_open = true;
                                        } else if g.has_actionable_update() {
                                            g.phase = UpdatePhase::Available;
                                        } else {
                                            g.phase = UpdatePhase::Idle;
                                        }
                                    }
                                }
                            }
                            last_auto_check = Some(Instant::now());
                            notify();
                        }
                    }

                    if stop_fn() || trig.load(AtomicOrdering::Relaxed) {
                        continue;
                    }
                    // Sleep cleanly on Condvar until next check interval (0 wakeups/sec in idle).
                    let sleep_dur = if enabled_fn() {
                        last_auto_check
                            .map(|t| cfg_bg.check_interval.saturating_sub(t.elapsed()))
                            .unwrap_or(cfg_bg.check_interval)
                            .max(Duration::from_secs(5))
                    } else {
                        Duration::from_secs(3600)
                    };
                    wait_interruptible(sleep_dur);
                }
            });
        }

        let repo_str = cfg_arc.repo.clone();
        let current_version_str = cfg_arc.current_version.clone();

        Self {
            state,
            cfg: cfg_arc,
            user_agent,
            trigger,
            cancel_download,
            wake_signal,
            on_update: on_update_arc,
            repo_str,
            current_version_str,
        }
    }

    pub fn disabled(repo: &'static str, current_version: &'static str) -> Self {
        let cfg = Arc::new(UpdaterConfig::for_github(repo, current_version));
        let user_agent = format!("{}/{}", cfg.app_id, cfg.current_version);
        let repo_str = cfg.repo.clone();
        let current_version_str = cfg.current_version.clone();
        Self {
            state: Arc::new(Mutex::new(UpdateState {
                disabled_by_env: true,
                ..Default::default()
            })),
            cfg,
            user_agent,
            trigger: Arc::new(AtomicBool::new(false)),
            cancel_download: Arc::new(AtomicBool::new(false)),
            wake_signal: Arc::new((Mutex::new(false), Condvar::new())),
            on_update: Arc::new(|| {}),
            repo_str,
            current_version_str,
        }
    }

    pub fn check_now(&self) {
        if let Ok(g) = self.state.lock() {
            if g.disabled_by_env {
                return;
            }
        }
        self.trigger.store(true, AtomicOrdering::Relaxed);
        let (lock, cvar) = &*self.wake_signal;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cvar.notify_all();
        }
    }
}

impl Drop for UpdaterHandle {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.wake_signal;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cvar.notify_all();
        }
    }
}

impl UpdaterHandle {

    pub fn snapshot(&self) -> UpdateState {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn open_modal(&self) {
        if let Ok(mut g) = self.state.lock() {
            g.modal_open = true;
        }
        (self.on_update)();
    }

    pub fn close_modal(&self) {
        if let Ok(mut g) = self.state.lock() {
            let mandatory_block = g
                .info
                .as_ref()
                .map(|i| i.is_newer && i.mandatory)
                .unwrap_or(false);
            if !mandatory_block {
                g.modal_open = false;
            }
        }
        (self.on_update)();
    }

    /// Snoozes the current update banner/badge for 24 hours (ignored when `mandatory == true`).
    pub fn snooze_24h(&self) {
        let mut to_save: Option<(String, u64)> = None;
        if let Ok(mut g) = self.state.lock() {
            if let Some((mandatory, tag)) = g
                .info
                .as_ref()
                .map(|i| (i.mandatory, i.latest_tag.clone()))
            {
                if mandatory {
                    return;
                }
                let until = unix_now_secs().saturating_add(SNOOZE_DURATION_SECS);
                g.snoozed_tag = Some(tag.clone());
                g.snoozed_until = Some(until);
                g.modal_open = false;
                to_save = Some((tag, until));
            } else {
                g.modal_open = false;
            }
        }
        if let Some((tag, until)) = to_save {
            save_snooze_state(&self.cfg.app_id, &tag, until);
            log_line(
                &self.cfg.app_id,
                &format!("Update {} snoozed for 24h (until {})", tag, until),
            );
        }
        (self.on_update)();
    }

    pub fn cancel_download(&self) {
        self.cancel_download.store(true, AtomicOrdering::SeqCst);
        log_line(&self.cfg.app_id, "User requested download cancellation");
    }

    /// Starts streaming download of the latest release in a background thread,
    /// checking free disk space, PE `MZ` header, and SHA-256 digest.
    pub fn start_download(&self) {
        let info = {
            let Ok(mut g) = self.state.lock() else {
                return;
            };
            if matches!(
                g.phase,
                UpdatePhase::Downloading { .. } | UpdatePhase::Verifying | UpdatePhase::Applying
            ) {
                return;
            }
            let Some(info) = g.info.clone() else {
                return;
            };
            if !info.is_newer {
                return;
            }
            let total = info.size;
            g.phase = UpdatePhase::Downloading {
                downloaded: 0,
                total,
                speed_bps: 0.0,
            };
            g.modal_open = true;
            g.last_error = None;
            info
        };

        self.cancel_download.store(false, AtomicOrdering::SeqCst);
        (self.on_update)();

        let st = self.state.clone();
        let cfg = self.cfg.clone();
        let ua = self.user_agent.clone();
        let cancel = self.cancel_download.clone();
        let notify = self.on_update.clone();

        std::thread::spawn(move || {
            let allow_mock_local = st.lock().map(|g| g.mock_mode).unwrap_or(false);
            let res = run_download_and_verify(
                &cfg,
                &info,
                &ua,
                allow_mock_local,
                &cancel,
                &st,
                &notify,
            );

            match res {
                Ok((staged_path, needs_uac, verified_sha256)) => {
                    log_line(
                        &cfg.app_id,
                        &format!(
                            "Update staged at {} (needs_uac={}, sha256_verified={})",
                            staged_path.display(),
                            needs_uac,
                            verified_sha256
                        ),
                    );
                    if let Ok(mut g) = st.lock() {
                        g.phase = UpdatePhase::ReadyToRestart {
                            staged_path,
                            needs_uac,
                            verified_sha256,
                        };
                        g.last_error = None;
                    }
                }
                Err(DownloadOutcome::Cancelled) => {
                    log_line(&cfg.app_id, "Download cancelled and temporary file removed");
                    if let Ok(mut g) = st.lock() {
                        g.phase = UpdatePhase::Available;
                        g.last_error = None;
                    }
                }
                Err(DownloadOutcome::Failed(err)) => {
                    log_line(
                        &cfg.app_id,
                        &format!("Download/verify error ({:?}): {}", err.kind, err.detail),
                    );
                    if let Ok(mut g) = st.lock() {
                        g.last_error = Some(err.detail.clone());
                        g.phase = UpdatePhase::Error(err);
                    }
                }
            }
            notify();
        });
    }

    /// Replaces the currently running executable with the staged & verified binary
    /// and launches the updated binary. On `Ok(())`, the caller should save its state
    /// and exit promptly so the new instance takes over.
    pub fn apply_and_restart(&self) -> Result<(), UpdateError> {
        let (staged_path, needs_uac) = {
            let Ok(mut g) = self.state.lock() else {
                return Err(UpdateError::new(UpdateErrorKind::Other, "State lock poisoned"));
            };
            match g.phase.clone() {
                UpdatePhase::ReadyToRestart {
                    staged_path,
                    needs_uac,
                    ..
                } => {
                    g.phase = UpdatePhase::Applying;
                    (staged_path, needs_uac)
                }
                _ => {
                    return Err(UpdateError::new(
                        UpdateErrorKind::Other,
                        "No staged update ready to apply",
                    ));
                }
            }
        };
        (self.on_update)();

        let current_exe = std::env::current_exe().map_err(|e| {
            let err = UpdateError::new(UpdateErrorKind::Other, format!("current_exe failed: {}", e));
            self.set_error(err.clone());
            err
        })?;

        let result = if needs_uac {
            apply_with_uac_helper(&self.cfg.app_id, &current_exe, &staged_path)
        } else {
            apply_in_place_and_relaunch(&self.cfg.app_id, &current_exe, &staged_path)
        };

        if let Err(ref err) = result {
            log_line(
                &self.cfg.app_id,
                &format!("Apply/restart failed ({:?}): {}", err.kind, err.detail),
            );
            self.set_error(err.clone());
        } else {
            log_line(
                &self.cfg.app_id,
                &format!("Update applied successfully; relaunching {}", current_exe.display()),
            );
        }

        result
    }

    fn set_error(&self, err: UpdateError) {
        if let Ok(mut g) = self.state.lock() {
            g.last_error = Some(err.detail.clone());
            g.phase = UpdatePhase::Error(err);
        }
        (self.on_update)();
    }

    pub fn app_id(&self) -> &str {
        &self.cfg.app_id
    }

    pub fn repo(&self) -> &str {
        &self.repo_str
    }

    pub fn current_version(&self) -> &str {
        &self.current_version_str
    }

    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Removes leftover `<exe>.old`, `<exe>.new`, `<exe>.tmp`, and `<exe>.part` files next
/// to the running executable and drains the persistent `pending_delete` queue.
/// If `--wait-pid=<pid>` was passed by the self-updater, waits briefly for the previous
/// process to exit before deleting its `.old` backup.
pub fn cleanup_old_update_files() {
    for arg in std::env::args().skip(1) {
        if let Some(pid_str) = arg.strip_prefix("--wait-pid=") {
            if let Ok(pid) = pid_str.trim().parse::<u32>() {
                if pid != 0 && pid != std::process::id() {
                    let _ = crate::win::wait_for_pid_exit(pid, 3000);
                }
            }
        }
    }

    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = cur.parent() else {
        return;
    };
    let Some(fname) = cur.file_name().and_then(|n| n.to_str()) else {
        return;
    };

    for suffix in [".old", ".new", ".tmp", ".part"] {
        let candidate = dir.join(format!("{}{}", fname, suffix));
        if candidate.exists() {
            match crate::replace::safe_delete_exe_with_retries(&candidate, Some(&cur), fname) {
                crate::replace::DeleteOutcome::Deleted
                | crate::replace::DeleteOutcome::AlreadyGone
                | crate::replace::DeleteOutcome::Skipped(_) => {}
                crate::replace::DeleteOutcome::Locked { path, .. } => {
                    let _ = crate::replace::enqueue_pending_delete(&path, fname);
                }
            }
        }
    }

    let _ = crate::replace::drain_default_pending_delete(&[cur]);
}

pub fn open_url(url: &str) {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return;
    }
    let verb = to_wide_local("open");
    let target = to_wide_local(trimmed);
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("Open failed: {}", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("Read failed: {}", e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{:02x}", b)).collect())
}

pub fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .or_else(|| raw.trim().strip_prefix("SHA256:"))
        .unwrap_or(raw.trim())
        .trim()
        .to_lowercase();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed)
    } else {
        None
    }
}

/// Parses semver tags including optional letter suffix (e.g. `v0.4.0c` -> `(0, 4, 0, "c")`).
pub fn parse_semver(s: &str) -> (u32, u32, u32, String) {
    let clean = version_without_build(s).trim_start_matches(['v', 'V']);
    let main = clean.split('-').next().unwrap_or(clean);
    let parts: Vec<&str> = main.split('.').collect();

    let major = parts.first().and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    let minor = parts.get(1).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    let (patch, suffix) = if let Some(p_raw) = parts.get(2) {
        let num_len = p_raw.bytes().take_while(|b| b.is_ascii_digit()).count();
        let num = p_raw[..num_len].parse::<u32>().unwrap_or(0);
        let suf = p_raw[num_len..].to_lowercase();
        (num, suf)
    } else {
        (0, String::new())
    };
    (major, minor, patch, suffix)
}

pub fn compare_semver(a: &str, b: &str) -> Ordering {
    parse_semver(a).cmp(&parse_semver(b))
        .then_with(|| compare_prerelease(prerelease_part(a), prerelease_part(b)))
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            for (a, b) in a.split('.').zip(b.split('.')) {
                let numeric = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
                let ord = match (numeric(a), numeric(b)) {
                    (true, true) => {
                        let a = a.trim_start_matches('0');
                        let b = b.trim_start_matches('0');
                        a.len().cmp(&b.len()).then_with(|| a.cmp(b))
                    }
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => a.cmp(b),
                };
                if ord != Ordering::Equal { return ord; }
            }
            a.split('.').count().cmp(&b.split('.').count())
        }
    }
}

fn version_without_build(tag: &str) -> &str {
    tag.trim().split('+').next().unwrap_or("")
}
fn prerelease_part(tag: &str) -> Option<&str> {
    version_without_build(tag).split_once('-').map(|(_, suffix)| suffix)
}


fn verify_download_url(url: &str, allow_local_mock: bool) -> Result<(), UpdateError> {
    let u = url.trim();
    if u.starts_with("https://") {
        return Ok(());
    }
    if allow_local_mock && (u.starts_with("file://") || Path::new(u).exists()) {
        return Ok(());
    }
    Err(UpdateError::new(
        UpdateErrorKind::Other,
        format!("Blocked non-HTTPS update URL: {}", u),
    ))
}

/// Parses either a GitHub Releases API JSON response or a custom manifest JSON.
pub fn parse_update_payload(body: &str, cfg: &UpdaterConfig) -> Result<UpdateInfo, UpdateError> {
    let clean_body = body.trim_start_matches('\u{feff}');
    let val: serde_json::Value = serde_json::from_str(clean_body)
        .map_err(|e| UpdateError::new(UpdateErrorKind::Other, format!("Invalid JSON: {}", e)))?;

    // Format 1: Custom manifest (`version` + `platforms["windows-x64"]`)
    if let Some(version_str) = val.get("version").and_then(|v| v.as_str()) {
        let tag = version_str.trim().to_string();
        let display_tag = if tag.starts_with(['v', 'V']) {
            tag
        } else {
            format!("v{}", tag)
        };
        let mandatory = val
            .get("mandatory")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let changelog = val
            .get("changelog")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let published_at = val
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .map(|s| s.chars().take(10).collect());

        let win = val
            .get("platforms")
            .and_then(|p| p.get("windows-x64").or_else(|| p.get("windows")));

        let download_url = win
            .and_then(|w| w.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.trim().to_string());
        let sha256 = win
            .and_then(|w| w.get("sha256"))
            .and_then(|s| s.as_str())
            .and_then(normalize_sha256_hex);
        let size = win.and_then(|w| w.get("size")).and_then(|s| s.as_u64()).unwrap_or(0);
        let release_url = val
            .get("releaseUrl")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://github.com/{}/releases/latest", cfg.repo));

        let is_newer = compare_semver(&display_tag, &cfg.current_version) == Ordering::Greater;
        return Ok(UpdateInfo {
            latest_tag: display_tag,
            release_url,
            is_newer,
            changelog,
            download_url,
            sha256,
            size,
            mandatory,
            published_at,
        });
    }

    // Format 2: GitHub Releases API (`tag_name`, `body`, `assets`)
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| UpdateError::new(UpdateErrorKind::Other, "No release tag found"))?
        .trim()
        .to_string();

    let html_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://github.com/{}/releases/latest", cfg.repo));

    let raw_body = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let mandatory = raw_body.to_lowercase().contains("[mandatory]");
    let changelog = raw_body
        .replace("[mandatory]", "")
        .replace("[MANDATORY]", "")
        .trim()
        .to_string();

    let published_at = val
        .get("published_at")
        .and_then(|v| v.as_str())
        .map(|s| s.chars().take(10).collect());

    let mut download_url = None;
    let mut sha256 = None;
    let mut size = 0u64;

    if let Some(assets) = val.get("assets").and_then(|v| v.as_array()) {
        let exact = assets.iter().find(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .map(|n| n.eq_ignore_ascii_case(&cfg.asset_name))
                .unwrap_or(false)
        });
        let chosen = exact.or_else(|| {
            assets.iter().find(|a| {
                a.get("name")
                    .and_then(|n| n.as_str())
                    .map(|n| n.to_lowercase().ends_with(".exe"))
                    .unwrap_or(false)
            })
        });
        if let Some(asset) = chosen {
            download_url = asset
                .get("browser_download_url")
                .and_then(|u| u.as_str())
                .map(|s| s.trim().to_string());
            size = asset.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
            sha256 = asset
                .get("digest")
                .and_then(|d| d.as_str())
                .and_then(normalize_sha256_hex);
        }
    }

    let is_newer = compare_semver(&tag, &cfg.current_version) == Ordering::Greater;
    Ok(UpdateInfo {
        latest_tag: tag,
        release_url: html_url,
        is_newer,
        changelog,
        download_url,
        sha256,
        size,
        mandatory,
        published_at,
    })
}

fn fetch_update_info(cfg: &UpdaterConfig, user_agent: &str) -> Result<UpdateInfo, UpdateError> {
    if let Ok(mock_path) = std::env::var("MONO_UPDATER_MOCK_JSON") {
        let trimmed = mock_path.trim();
        if !trimmed.is_empty() {
            let body = fs::read_to_string(trimmed).map_err(|e| {
                UpdateError::new(
                    UpdateErrorKind::Other,
                    format!("Failed to read MONO_UPDATER_MOCK_JSON ({}): {}", trimmed, e),
                )
            })?;
            return parse_update_payload(&body, cfg);
        }
    }

    let url = cfg
        .manifest_url
        .clone()
        .unwrap_or_else(|| format!("https://api.github.com/repos/{}/releases/latest", cfg.repo));
    verify_download_url(&url, false)?;
    let body = wininet_get_text(&url, user_agent)?;
    parse_update_payload(&body, cfg)
}

enum DownloadOutcome {
    Cancelled,
    Failed(UpdateError),
}

fn check_disk_free_space(dir: &Path, required_bytes: u64) -> Result<(), UpdateError> {
    let dir_w = to_wide_local(&dir.to_string_lossy());
    let mut free_avail: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            dir_w.as_ptr(),
            &mut free_avail as *mut u64,
            null_mut(),
            null_mut(),
        )
    };
    if ok != 0 && free_avail < required_bytes {
        return Err(UpdateError::new(
            UpdateErrorKind::InsufficientDiskSpace,
            format!(
                "Need {} MB free in {}, only {} MB available",
                required_bytes / (1024 * 1024),
                dir.display(),
                free_avail / (1024 * 1024)
            ),
        ));
    }
    Ok(())
}

/// Checks whether the current process has write access in `dir` by creating and deleting a tiny probe.
fn can_write_in_dir(dir: &Path) -> bool {
    let probe = dir.join(format!(".mono_upd_probe_{}", std::process::id()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn run_download_and_verify(
    cfg: &UpdaterConfig,
    info: &UpdateInfo,
    user_agent: &str,
    allow_mock_local: bool,
    cancel: &Arc<AtomicBool>,
    state: &Arc<Mutex<UpdateState>>,
    notify: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(PathBuf, bool, bool), DownloadOutcome> {
    let url = info.download_url.as_deref().ok_or_else(|| {
        DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::Other,
            format!("Release {} has no Windows .exe asset", info.latest_tag),
        ))
    })?;
    verify_download_url(url, allow_mock_local).map_err(DownloadOutcome::Failed)?;

    let cur_exe = std::env::current_exe().map_err(|e| {
        DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::Other,
            format!("current_exe failed: {}", e),
        ))
    })?;
    let exe_dir = cur_exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let exe_name = cur_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&cfg.asset_name);

    let (staged_path, staging_dir, needs_uac) = if can_write_in_dir(&exe_dir) {
        (
            exe_dir.join(format!("{}.new", exe_name)),
            exe_dir.clone(),
            false,
        )
    } else {
        let tmp = std::env::temp_dir();
        (
            tmp.join(format!("mono_update_{}_{}.exe.new", cfg.app_id, std::process::id())),
            tmp,
            true,
        )
    };

    let required_bytes = info.size.saturating_mul(2).saturating_add(DISK_HEADROOM_BYTES);
    check_disk_free_space(&staging_dir, required_bytes).map_err(DownloadOutcome::Failed)?;

    let _ = fs::remove_file(&staged_path);

    // Download (HTTPS via WinINet, or local file copy when MONO_UPDATER_MOCK_JSON is active)
    if allow_mock_local && !url.starts_with("https://") {
        let local_src = url.strip_prefix("file:///").or_else(|| url.strip_prefix("file://")).unwrap_or(url);
        download_local_mock(Path::new(local_src), &staged_path, cancel, state, notify)?;
    } else {
        download_https_wininet(
            url,
            user_agent,
            info.size,
            &staged_path,
            cancel,
            state,
            notify,
        )?;
    }

    if cancel.load(AtomicOrdering::SeqCst) {
        let _ = fs::remove_file(&staged_path);
        return Err(DownloadOutcome::Cancelled);
    }

    // Move to Verifying phase
    if let Ok(mut g) = state.lock() {
        g.phase = UpdatePhase::Verifying;
    }
    notify();

    // 1. Validate PE header & minimum size
    let meta = fs::metadata(&staged_path).map_err(|e| {
        let _ = fs::remove_file(&staged_path);
        DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::InvalidBinary,
            format!("Stat staged file failed: {}", e),
        ))
    })?;

    let min_bytes = if allow_mock_local {
        MIN_MOCK_EXE_BYTES
    } else {
        MIN_PROD_EXE_BYTES
    };
    if meta.len() < min_bytes {
        let _ = fs::remove_file(&staged_path);
        return Err(DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::InvalidBinary,
            format!("Downloaded binary too small ({} bytes)", meta.len()),
        )));
    }

    let mut magic = [0u8; 2];
    let head_ok = File::open(&staged_path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == *b"MZ";
    if !head_ok {
        let _ = fs::remove_file(&staged_path);
        return Err(DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::InvalidBinary,
            "Missing PE MZ header",
        )));
    }

    // 2. Mandatory SHA-256 verification before allowing binary swap
    let actual_sha = compute_file_sha256(&staged_path).map_err(|e| {
        let _ = fs::remove_file(&staged_path);
        DownloadOutcome::Failed(UpdateError::new(UpdateErrorKind::Other, e))
    })?;

    let Some(ref expected_sha) = info.sha256 else {
        let _ = fs::remove_file(&staged_path);
        return Err(DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::ChecksumMismatch,
            "Release metadata is missing required SHA-256 digest",
        )));
    };
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        let _ = fs::remove_file(&staged_path);
        return Err(DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::ChecksumMismatch,
            format!("SHA-256 mismatch: expected {}, got {}", expected_sha, actual_sha),
        )));
    }
    let verified_sha256 = true;

    Ok((staged_path, needs_uac, verified_sha256))
}

fn download_local_mock(
    src: &Path,
    dest: &Path,
    cancel: &Arc<AtomicBool>,
    state: &Arc<Mutex<UpdateState>>,
    notify: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), DownloadOutcome> {
    let mut reader = File::open(src).map_err(|e| {
        DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::OfflineOrUnreachable,
            format!("Mock source open failed ({}): {}", src.display(), e),
        ))
    })?;
    let total = reader.metadata().map(|m| m.len()).unwrap_or(0);
    let mut writer = File::create(dest).map_err(|e| {
        DownloadOutcome::Failed(UpdateError::new(
            UpdateErrorKind::PermissionDenied,
            format!("Create staged file failed: {}", e),
        ))
    })?;

    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    let started = Instant::now();
    loop {
        if cancel.load(AtomicOrdering::SeqCst) {
            drop(writer);
            let _ = fs::remove_file(dest);
            return Err(DownloadOutcome::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(dest);
            DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::DownloadInterrupted,
                format!("Mock read error: {}", e),
            ))
        })?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(dest);
            DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::InsufficientDiskSpace,
                format!("Write error: {}", e),
            ))
        })?;
        written += n as u64;
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        if let Ok(mut g) = state.lock() {
            g.phase = UpdatePhase::Downloading {
                downloaded: written,
                total,
                speed_bps: written as f64 / elapsed,
            };
        }
        notify();
    }
    let _ = writer.flush();
    Ok(())
}

fn download_https_wininet(
    url: &str,
    user_agent: &str,
    expected_size: u64,
    dest: &Path,
    cancel: &Arc<AtomicBool>,
    state: &Arc<Mutex<UpdateState>>,
    notify: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), DownloadOutcome> {
    unsafe {
        let ua_w = to_wide_local(user_agent);
        let h_inet = InternetHandle::new(InternetOpenW(
            ua_w.as_ptr(),
            INTERNET_OPEN_TYPE_PRECONFIG,
            null(),
            null(),
            0,
        ))
        .ok_or_else(|| {
            DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                "InternetOpenW failed",
            ))
        })?;
        configure_wininet_timeouts(h_inet.as_ptr(), 30_000);

        let url_w = to_wide_local(url);
        let flags = INTERNET_FLAG_SECURE | INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE;
        let h_url = InternetHandle::new(InternetOpenUrlW(
            h_inet.as_ptr(),
            url_w.as_ptr(),
            null(),
            0,
            flags,
            0,
        ))
        .ok_or_else(|| {
            DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                "Download request failed",
            ))
        })?;
        verify_final_https_url(h_url.as_ptr()).map_err(DownloadOutcome::Failed)?;

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        if HttpQueryInfoW(
            h_url.as_ptr(),
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            &mut status_code as *mut u32 as *mut _,
            &mut status_len,
            null_mut(),
        ) != 0
            && status_code >= 400
        {
            return Err(DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                format!("HTTP {}", status_code),
            )));
        }

        let mut content_len: u32 = 0;
        let mut cl_size: u32 = std::mem::size_of::<u32>() as u32;
        let total = if HttpQueryInfoW(
            h_url.as_ptr(),
            HTTP_QUERY_CONTENT_LENGTH | HTTP_QUERY_FLAG_NUMBER,
            &mut content_len as *mut u32 as *mut _,
            &mut cl_size,
            null_mut(),
        ) != 0
            && content_len > 0
        {
            content_len as u64
        } else {
            expected_size
        };

        let mut file = File::create(dest).map_err(|e| {
            DownloadOutcome::Failed(UpdateError::new(
                UpdateErrorKind::PermissionDenied,
                format!("Create file failed: {}", e),
            ))
        })?;

        let mut chunk = vec![0u8; 32 * 1024];
        let mut written = 0u64;
        let mut last_tick = Instant::now();
        let mut bytes_in_tick = 0u64;
        let mut smooth_bps = 0.0_f64;
        let mut outcome: Result<(), DownloadOutcome> = Ok(());

        loop {
            if cancel.load(AtomicOrdering::SeqCst) {
                outcome = Err(DownloadOutcome::Cancelled);
                break;
            }
            let mut read: u32 = 0;
            let ok = InternetReadFile(
                h_url.as_ptr(),
                chunk.as_mut_ptr() as *mut _,
                chunk.len() as u32,
                &mut read,
            );
            if ok == 0 {
                outcome = Err(DownloadOutcome::Failed(UpdateError::new(
                    UpdateErrorKind::DownloadInterrupted,
                    "Connection interrupted while downloading",
                )));
                break;
            }
            if read == 0 {
                break;
            }
            if let Err(e) = file.write_all(&chunk[..read as usize]) {
                let kind = if e.raw_os_error() == Some(112) {
                    UpdateErrorKind::InsufficientDiskSpace
                } else {
                    UpdateErrorKind::Other
                };
                outcome = Err(DownloadOutcome::Failed(UpdateError::new(
                    kind,
                    format!("Disk write error: {}", e),
                )));
                break;
            }

            written += read as u64;
            bytes_in_tick += read as u64;

            let dt = last_tick.elapsed();
            if dt >= Duration::from_millis(120) {
                let inst_bps = bytes_in_tick as f64 / dt.as_secs_f64().max(0.001);
                smooth_bps = if smooth_bps <= 0.0 {
                    inst_bps
                } else {
                    smooth_bps * 0.65 + inst_bps * 0.35
                };
                last_tick = Instant::now();
                bytes_in_tick = 0;

                if let Ok(mut g) = state.lock() {
                    g.phase = UpdatePhase::Downloading {
                        downloaded: written,
                        total: total.max(written),
                        speed_bps: smooth_bps,
                    };
                }
                notify();
            }
        }

        let _ = file.flush();
        drop(file);

        if outcome.is_err() {
            let _ = fs::remove_file(dest);
        } else {
            if let Ok(mut g) = state.lock() {
                g.phase = UpdatePhase::Downloading {
                    downloaded: written,
                    total: total.max(written),
                    speed_bps: smooth_bps,
                };
            }
            notify();
        }

        outcome
    }
}

fn apply_in_place_and_relaunch(
    app_id: &str,
    current_exe: &Path,
    staged_path: &Path,
) -> Result<(), UpdateError> {
    let dir = current_exe
        .parent()
        .ok_or_else(|| UpdateError::new(UpdateErrorKind::Other, "Invalid executable directory"))?;
    let fname = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| UpdateError::new(UpdateErrorKind::Other, "Invalid executable filename"))?;

    let backup_exe = dir.join(format!("{}.old", fname));
    if backup_exe.exists() {
        let _ = crate::replace::safe_delete_exe_with_retries(&backup_exe, Some(current_exe), fname);
    }

    // On Windows, a running `.exe` can be renamed (not overwritten) while open.
    fs::rename(current_exe, &backup_exe).map_err(|e| {
        let kind = if e.kind() == std::io::ErrorKind::PermissionDenied {
            UpdateErrorKind::PermissionDenied
        } else {
            UpdateErrorKind::Other
        };
        UpdateError::new(kind, format!("Failed to move current exe aside: {}", e))
    })?;

    if let Err(e) = fs::rename(staged_path, current_exe) {
        // Roll back immediately so the app is never left broken
        if let Err(rb_err) = fs::rename(&backup_exe, current_exe) {
            log_line(app_id, &format!("Rollback rename failed: {}", rb_err));
        }
        let kind = if e.kind() == std::io::ErrorKind::PermissionDenied {
            UpdateErrorKind::PermissionDenied
        } else {
            UpdateErrorKind::Other
        };
        return Err(UpdateError::new(
            kind,
            format!("Failed to install new exe (rolled back): {}", e),
        ));
    }

    // Record `.old` in `pending_delete` as a crash-safe fallback; the relaunched process
    // waits for our PID and removes `.old` cleanly on startup.
    if let Err(e) = crate::replace::enqueue_pending_delete(&backup_exe, fname) {
        log_line(app_id, &format!("pending_delete enqueue note: {}", e));
    }

    log_line(
        app_id,
        &format!("Swapped {} -> launching updated binary", current_exe.display()),
    );

    let mut cmd = std::process::Command::new(current_exe);
    cmd.arg("--restarting")
        .arg(format!("--wait-pid={}", std::process::id()))
        .current_dir(dir);
    if let Err(e) = cmd.creation_flags(CREATE_NO_WINDOW).spawn() {
        // Restore previous executable if the new binary failed to launch
        let failed_tmp = dir.join(format!("{}.tmp", fname));
        let _ = crate::replace::remove_temp_file_explicit(&failed_tmp);
        if fs::rename(current_exe, &failed_tmp).is_ok() {
            if let Err(rb_err) = fs::rename(&backup_exe, current_exe) {
                log_line(app_id, &format!("Relaunch rollback rename failed: {}", rb_err));
            }
            let _ = crate::replace::remove_temp_file_explicit(&failed_tmp);
        }
        return Err(UpdateError::new(
            UpdateErrorKind::Other,
            format!("Updated exe failed to launch (rolled back): {}", e),
        ));
    }

    Ok(())
}

fn apply_with_uac_helper(
    app_id: &str,
    current_exe: &Path,
    staged_path: &Path,
) -> Result<(), UpdateError> {
    let pid = std::process::id();
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{}}; \
         Start-Sleep -Milliseconds 350; \
         Move-Item -LiteralPath '{src}' -Destination '{dst}' -Force; \
         Start-Process -FilePath '{dst}' -ArgumentList '--restarting' -WorkingDirectory '{cwd}'",
        pid = pid,
        src = esc(staged_path),
        dst = esc(current_exe),
        cwd = esc(current_exe.parent().unwrap_or_else(|| Path::new("."))),
    );

    log_line(app_id, "Requesting UAC elevation to replace protected executable");

    let verb = to_wide_local("runas");
    let file = to_wide_local("powershell.exe");
    let params = to_wide_local(&format!(
        "-NoProfile -WindowStyle Hidden -Command \"{}\"",
        script.replace('"', "\\\"")
    ));

    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            null(),
            SW_HIDE,
        ) as isize
    };

    if rc <= 32 {
        return Err(UpdateError::new(
            UpdateErrorKind::PermissionDenied,
            format!("UAC elevation declined or failed (code {})", rc),
        ));
    }
    Ok(())
}

fn wininet_get_text(url: &str, user_agent: &str) -> Result<String, UpdateError> {
    unsafe {
        let ua_w = to_wide_local(user_agent);
        let h_inet = InternetHandle::new(InternetOpenW(
            ua_w.as_ptr(),
            INTERNET_OPEN_TYPE_PRECONFIG,
            null(),
            null(),
            0,
        ))
        .ok_or_else(|| {
            UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                "InternetOpenW failed",
            )
        })?;
        configure_wininet_timeouts(h_inet.as_ptr(), 20_000);

        let headers = "Accept: application/vnd.github+json\r\n";
        let headers_w = to_wide_local(headers);
        let url_w = to_wide_local(url);
        let flags = INTERNET_FLAG_SECURE | INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE;

        let h_url = InternetHandle::new(InternetOpenUrlW(
            h_inet.as_ptr(),
            url_w.as_ptr(),
            headers_w.as_ptr(),
            (headers_w.len().saturating_sub(1)) as u32,
            flags,
            0,
        ))
        .ok_or_else(|| {
            UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                "Network request failed",
            )
        })?;
        verify_final_https_url(h_url.as_ptr())?;

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        if HttpQueryInfoW(
            h_url.as_ptr(),
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            &mut status_code as *mut u32 as *mut _,
            &mut status_len,
            null_mut(),
        ) != 0
            && status_code >= 400
        {
            return Err(UpdateError::new(
                UpdateErrorKind::OfflineOrUnreachable,
                format!("HTTP {}", status_code),
            ));
        }

        let mut buf = Vec::with_capacity(16 * 1024);
        let mut chunk = [0u8; 4096];
        loop {
            let mut read: u32 = 0;
            let ok = InternetReadFile(
                h_url.as_ptr(),
                chunk.as_mut_ptr() as *mut _,
                chunk.len() as u32,
                &mut read,
            );
            if ok == 0 || read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read as usize]);
            if buf.len() > 512 * 1024 {
                break;
            }
        }

        String::from_utf8(buf)
            .map_err(|_| UpdateError::new(UpdateErrorKind::Other, "Non-UTF8 server response"))
    }
}

fn app_state_dir(app_id: &str) -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join(app_id)
}

fn load_snooze_state(app_id: &str) -> (Option<String>, Option<u64>) {
    let path = app_state_dir(app_id).join("updater_state.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else {
        return (None, None);
    };
    let tag = v
        .get("snoozed_tag")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());
    let until = v.get("snoozed_until").and_then(|u| u.as_u64());
    (tag, until)
}

fn save_snooze_state(app_id: &str, tag: &str, until: u64) {
    let path = app_state_dir(app_id).join("updater_state.json");
    let payload = serde_json::json!({
        "snoozed_tag": tag,
        "snoozed_until": until,
    });
    let _ = crate::win::atomic_write(&path, payload.to_string().as_bytes());
}

fn log_line(app_id: &str, msg: &str) {
    let dir = app_state_dir(app_id);
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("updater.log");
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let _ = fs::remove_file(&path);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] {}", unix_now_secs(), msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_suffixes() {
        assert_eq!(compare_semver("v0.2.0", "0.1.3"), Ordering::Greater);
        assert_eq!(compare_semver("v0.4.0c", "0.4.0b"), Ordering::Greater);
        assert_eq!(compare_semver("v0.4.1", "0.4.0c"), Ordering::Greater);
        assert_eq!(compare_semver("v1.0.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_semver("v0.1.2", "0.1.3"), Ordering::Less);
        assert_eq!(compare_semver("1.0.0", "1.0.0-rc.1"), Ordering::Greater);
        assert_eq!(compare_semver("1.0.0-rc.10", "1.0.0-rc.2"), Ordering::Greater);
        assert_eq!(compare_semver("1.0.0-alpha.1", "1.0.0-alpha"), Ordering::Greater);
        assert_eq!(compare_semver("1.0.0-alpha.1", "1.0.0-alpha.beta"), Ordering::Less);
        assert_eq!(compare_semver("1.0.0+build.2", "1.0.0+build.1"), Ordering::Equal);
        assert_eq!(compare_semver("0.4.0c", "0.4.0b"), Ordering::Greater);
    }

    #[test]
    fn parses_github_release_with_digest_and_mandatory() {
        let cfg = UpdaterConfig::for_github("panicattack123123/monohub", "0.1.3");
        let sha = "1e55240fce5065a11cf51db51c32528027ad17f83575ec71cdee1112efa3cd64";
        let body = format!(
            r#"{{
                "tag_name": "v0.2.0",
                "html_url": "https://github.com/panicattack123123/monohub/releases/tag/v0.2.0",
                "published_at": "2026-12-23T12:00:00Z",
                "body": "[mandatory]\n- Built-in auto-updater\n- SHA-256 verification",
                "assets": [{{
                    "name": "monohub.exe",
                    "size": 6784000,
                    "digest": "sha256:{sha}",
                    "browser_download_url": "https://github.com/panicattack123123/monohub/releases/download/v0.2.0/monohub.exe"
                }}]
            }}"#
        );
        let info = parse_update_payload(&body, &cfg).unwrap();
        assert!(info.is_newer);
        assert!(info.mandatory);
        assert_eq!(info.latest_tag, "v0.2.0");
        assert_eq!(info.sha256.as_deref(), Some(sha));
        assert_eq!(info.size, 6784000);
        assert_eq!(info.published_at.as_deref(), Some("2026-12-23"));
        assert!(!info.changelog.contains("[mandatory]"));
        assert!(info.changelog.contains("Built-in auto-updater"));
    }

    #[test]
    fn parses_custom_manifest_format() {
        let cfg = UpdaterConfig::for_github("panicattack123123/monohub", "1.0.0");
        let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let body = format!(
            r#"{{
                "app": "monohub",
                "version": "1.2.0",
                "mandatory": false,
                "releaseDate": "2026-12-23T12:00:00Z",
                "changelog": "- Faster startup",
                "platforms": {{
                    "windows-x64": {{
                        "url": "https://example.com/monohub.exe",
                        "sha256": "{sha}",
                        "size": 7000000
                    }}
                }}
            }}"#
        );
        let info = parse_update_payload(&body, &cfg).unwrap();
        assert!(info.is_newer);
        assert!(!info.mandatory);
        assert_eq!(info.latest_tag, "v1.2.0");
        assert_eq!(info.sha256.as_deref(), Some(sha));
        assert_eq!(info.download_url.as_deref(), Some("https://example.com/monohub.exe"));
        assert_eq!(info.size, 7000000);
    }

    #[test]
    fn rejects_non_https_in_production() {
        assert!(verify_download_url("https://github.com/a/b.exe", false).is_ok());
        assert!(verify_download_url("http://github.com/a/b.exe", false).is_err());
        assert!(verify_download_url("file:///C:/temp/a.exe", false).is_err());
    }

    #[test]
    fn sha256_computes_exact_hex() {
        let dir = std::env::temp_dir().join("mono_core_sha_test");
        let _ = fs::create_dir_all(&dir);
        let f = dir.join("sample.bin");
        fs::write(&f, b"MZ\x90\x00mono-test").unwrap();
        let h1 = compute_file_sha256(&f).unwrap();
        let h2 = compute_file_sha256(&f).unwrap();
        assert_eq!(h1.len(), 64);
        assert_eq!(h1, h2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_download_blocks_tampered_sha256_and_accepts_valid_sha256() {
        let dir = std::env::temp_dir().join(format!("mono_core_dl_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let payload = dir.join("fake_release.exe");
        let mut content = b"MZ\x90\x00".to_vec();
        content.extend_from_slice(&[0x42u8; 256]);
        fs::write(&payload, &content).unwrap();

        let good_sha = compute_file_sha256(&payload).unwrap();
        let bad_sha = "0".repeat(64);

        let cfg = UpdaterConfig::for_github("panicattack123123/monohub", "0.1.0");
        let cancel = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(UpdateState {
            mock_mode: true,
            ..Default::default()
        }));
        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});

        // 1. Tampered SHA-256 must fail with ChecksumMismatch
        let bad_info = UpdateInfo {
            latest_tag: "v9.9.9".into(),
            release_url: "https://github.com/panicattack123123/monohub/releases/latest".into(),
            is_newer: true,
            changelog: "test".into(),
            download_url: Some(payload.to_string_lossy().to_string()),
            sha256: Some(bad_sha),
            size: content.len() as u64,
            mandatory: false,
            published_at: None,
        };
        let res_bad =
            run_download_and_verify(&cfg, &bad_info, "test/1.0", true, &cancel, &state, &notify);
        match res_bad {
            Err(DownloadOutcome::Failed(err)) => {
                assert_eq!(err.kind, UpdateErrorKind::ChecksumMismatch);
            }
            _ => panic!("Expected ChecksumMismatch for tampered SHA-256"),
        }

        // 1b. Missing SHA-256 digest must also be blocked before staging succeeds
        let missing_sha_info = UpdateInfo {
            sha256: None,
            ..bad_info.clone()
        };
        let res_missing = run_download_and_verify(
            &cfg,
            &missing_sha_info,
            "test/1.0",
            true,
            &cancel,
            &state,
            &notify,
        );
        match res_missing {
            Err(DownloadOutcome::Failed(err)) => {
                assert_eq!(err.kind, UpdateErrorKind::ChecksumMismatch);
            }
            _ => panic!("Expected ChecksumMismatch when SHA-256 digest is absent"),
        }

        // 2. Matching SHA-256 must pass and stage a verified file
        let good_info = UpdateInfo {
            sha256: Some(good_sha),
            ..bad_info
        };
        let res_good =
            run_download_and_verify(&cfg, &good_info, "test/1.0", true, &cancel, &state, &notify);
        match res_good {
            Ok((staged, _needs_uac, verified_sha)) => {
                assert!(verified_sha);
                assert!(staged.exists());
                let _ = fs::remove_file(&staged);
            }
            Err(_) => panic!("Expected Ok for valid SHA-256"),
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
