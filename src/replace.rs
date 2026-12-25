//! Safe executable replacement primitives, path guards, command-line rewriters,
//! and persistent `pending_delete` queue shared across `mono-core` and `monohub`.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_READ,
    KEY_WRITE, REG_SZ,
};

use crate::win::{atomic_write, to_wide};

const DELETE_MAX_ATTEMPTS: usize = 10;
const DELETE_RETRY_DELAY_MS: u64 = 150;
const MONOPRESS_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "flv"];
const PROTECTED_LOCAL_DATA_DIRS: &[&str] = &[
    "monohub",
    "monobar",
    "monomix",
    "monotrack",
    "monoled",
    "monovpn",
    "monocap",
    "monopress",
];

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalizes a Windows path for reliable case-insensitive comparison:
/// - resolves via `fs::canonicalize` when the target exists;
/// - otherwise performs lexical normalization of `.` / `..` components;
/// - strips `\\?\UNC\` (to `\\`) and `\\?\` verbatim prefixes;
/// - lowercases and trims trailing separators.
pub fn normalize_windows_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path));
    normalize_path_str(&resolved.to_string_lossy())
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn normalize_path_str(raw: &str) -> String {
    let replaced = raw.trim().replace('/', "\\");
    let stripped = if let Some(unc) = replaced
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| replaced.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{}", unc)
    } else if let Some(rest) = replaced.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        replaced
    };

    let mut clean = stripped.to_lowercase();
    // Preserve root like `c:\` while trimming redundant trailing backslashes
    while clean.len() > 3 && clean.ends_with('\\') {
        clean.pop();
    }
    clean
}

/// Same-path guard: returns `true` when `a` and `b` refer to the same Windows path
/// (ignoring case, forward/back slashes, `.`/`..`, and `\\?\` prefixes).
pub fn is_same_path(a: &Path, b: &Path) -> bool {
    let na = normalize_windows_path(a);
    let nb = normalize_windows_path(b);
    !na.is_empty() && na == nb
}

/// Returns `true` when `path` resides inside a Cargo build directory:
/// `...\target\debug\...`, `...\target\release\...`, or `...\target\<triple>\(debug|release)\...`.
pub fn is_dev_build_path(path: &Path) -> bool {
    let norm = normalize_windows_path(path);
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 3 {
        return false;
    }
    // Check parent directories only (exclude the final file name itself)
    let dirs = &parts[..parts.len() - 1];
    for i in 0..dirs.len() {
        if dirs[i] == "target" {
            if let Some(&next) = dirs.get(i + 1) {
                if next == "debug" || next == "release" {
                    return true;
                }
                if let Some(&after_triple) = dirs.get(i + 2) {
                    if after_triple == "debug" || after_triple == "release" {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Returns `true` when `file_name` matches `<expected_exe_name>` or one of its
/// directly associated replacement temp/backup suffixes (`.old`, `.tmp`, `.part`, `.new`).
pub fn matches_expected_exe_family(file_name: &str, expected_exe_name: &str) -> bool {
    let f = file_name.to_ascii_lowercase();
    let e = expected_exe_name.to_ascii_lowercase();
    if e.is_empty() || !e.ends_with(".exe") {
        return false;
    }
    f == e
        || f == format!("{}.old", e)
        || f == format!("{}.tmp", e)
        || f == format!("{}.part", e)
        || f == format!("{}.new", e)
}

fn is_path_under(path_norm: &str, dir_norm: &str) -> bool {
    if dir_norm.is_empty() {
        return false;
    }
    if path_norm == dir_norm {
        return true;
    }
    path_norm
        .strip_prefix(dir_norm)
        .is_some_and(|rest| rest.starts_with('\\'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteSkipReason {
    SamePath,
    FilenameMismatch,
    ProtectedDataDir,
    DevBuildSkipped,
    NotRegularFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    AlreadyGone,
    Skipped(DeleteSkipReason),
    Locked { path: PathBuf, error: String },
}

/// Pure safety policy check (accepting explicit env paths so unit tests run deterministically).
pub fn check_delete_safety_with_env(
    target: &Path,
    protected_new_path: Option<&Path>,
    expected_exe_name: &str,
    appdata_dir: Option<&Path>,
    localappdata_dir: Option<&Path>,
) -> Result<(), DeleteSkipReason> {
    if let Some(new_p) = protected_new_path {
        if is_same_path(target, new_p) {
            return Err(DeleteSkipReason::SamePath);
        }
    }

    let Some(fname) = target.file_name().and_then(|s| s.to_str()) else {
        return Err(DeleteSkipReason::FilenameMismatch);
    };
    if !matches_expected_exe_family(fname, expected_exe_name) {
        return Err(DeleteSkipReason::FilenameMismatch);
    }

    let norm_target = normalize_windows_path(target);

    // Never touch anything inside %APPDATA% (all configs, notes, clipboard, stats, profiles)
    if let Some(appdata) = appdata_dir {
        let appdata_norm = normalize_windows_path(appdata);
        if is_path_under(&norm_target, &appdata_norm) {
            return Err(DeleteSkipReason::ProtectedDataDir);
        }
    }

    // Never touch per-app data folders inside %LOCALAPPDATA% (e.g. %LOCALAPPDATA%\monovpn, monohub)
    if let Some(local) = localappdata_dir {
        let local_norm = normalize_windows_path(local);
        for protected_sub in PROTECTED_LOCAL_DATA_DIRS {
            let sub_norm = format!("{}\\{}", local_norm, protected_sub);
            if is_path_under(&norm_target, &sub_norm) {
                return Err(DeleteSkipReason::ProtectedDataDir);
            }
        }
    }

    if is_dev_build_path(target) {
        return Err(DeleteSkipReason::DevBuildSkipped);
    }

    Ok(())
}

fn clear_windows_readonly_attr(path: &Path) -> Result<(), String> {
    let wide = to_wide(&path.to_string_lossy());
    unsafe {
        let attrs = GetFileAttributesW(wide.as_ptr());
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if (attrs & FILE_ATTRIBUTE_READONLY) != 0 {
            let next = attrs & !FILE_ATTRIBUTE_READONLY;
            if SetFileAttributesW(wide.as_ptr(), next) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
        }
    }
    Ok(())
}

/// Checks safety guards and deletes a single `.exe` (or its `.old`/`.tmp`/`.part`/`.new` sibling),
/// clearing readonly if needed and retrying on transient Windows sharing/AV locks.
pub fn safe_delete_exe_with_retries(
    target: &Path,
    protected_new_path: Option<&Path>,
    expected_exe_name: &str,
) -> DeleteOutcome {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let localappdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    if let Err(reason) = check_delete_safety_with_env(
        target,
        protected_new_path,
        expected_exe_name,
        appdata.as_deref(),
        localappdata.as_deref(),
    ) {
        return DeleteOutcome::Skipped(reason);
    }

    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return DeleteOutcome::AlreadyGone,
        Err(e) => {
            return DeleteOutcome::Locked {
                path: target.to_path_buf(),
                error: e.to_string(),
            };
        }
    };

    if !meta.file_type().is_file() {
        return DeleteOutcome::Skipped(DeleteSkipReason::NotRegularFile);
    }

    if meta.permissions().readonly() {
        if let Err(e) = clear_windows_readonly_attr(target) {
            return DeleteOutcome::Locked {
                path: target.to_path_buf(),
                error: format!("Failed to clear readonly flag: {}", e),
            };
        }
    }

    let mut last_err = String::new();
    for attempt in 0..DELETE_MAX_ATTEMPTS {
        match fs::remove_file(target) {
            Ok(()) => return DeleteOutcome::Deleted,
            Err(e) if e.kind() == ErrorKind::NotFound => return DeleteOutcome::AlreadyGone,
            Err(e) => {
                let raw = e.raw_os_error();
                let transient_lock = e.kind() == ErrorKind::PermissionDenied
                    || matches!(raw, Some(5) | Some(32) | Some(33));
                last_err = e.to_string();
                if transient_lock && attempt + 1 < DELETE_MAX_ATTEMPTS {
                    std::thread::sleep(Duration::from_millis(DELETE_RETRY_DELAY_MS));
                    continue;
                }
                return DeleteOutcome::Locked {
                    path: target.to_path_buf(),
                    error: last_err,
                };
            }
        }
    }

    DeleteOutcome::Locked {
        path: target.to_path_buf(),
        error: last_err,
    }
}

/// Removes a temporary staging file we created ourselves (e.g. `.tmp` / `.part`),
/// returning an explicit error string instead of silently swallowing failures.
pub fn remove_temp_file_explicit(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.file_type().is_file() {
                return Err(format!("Refusing to remove non-file temp path: {}", path.display()));
            }
            if meta.permissions().readonly() {
                clear_windows_readonly_attr(path)
                    .map_err(|e| format!("Clear readonly failed ({}): {}", path.display(), e))?;
            }
            fs::remove_file(path)
                .map_err(|e| format!("Remove temp file failed ({}): {}", path.display(), e))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Stat temp file failed ({}): {}", path.display(), e)),
    }
}

// ---------------------------------------------------------------------------
// Persistent `pending_delete` queue (%LOCALAPPDATA%\mono\pending_delete.json)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingDeleteEntry {
    pub path: String,
    pub expected_exe_name: String,
    pub added_at_unix: u64,
}

#[derive(Debug, Clone, Default)]
pub struct CleanupReport {
    pub deleted: Vec<PathBuf>,
    pub pruned_missing: usize,
    pub remaining: Vec<(PathBuf, String)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PendingDeleteQueue {
    pub entries: Vec<PendingDeleteEntry>,
}

impl PendingDeleteQueue {
    pub fn default_path() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("mono")
            .join("pending_delete.json")
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(raw.trim_start_matches('\u{feff}')).unwrap_or_default()
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Serialize pending_delete failed: {}", e))?;
        atomic_write(path, json.as_bytes())
            .map_err(|e| format!("Write pending_delete failed: {}", e))
    }

    pub fn save_default(&self) -> Result<(), String> {
        self.save_to(&Self::default_path())
    }

    /// Adds `target` to the queue (deduplicated by normalized Windows path).
    /// Returns `true` if a new entry was inserted.
    pub fn push(&mut self, target: &Path, expected_exe_name: &str) -> bool {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        let localappdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        if check_delete_safety_with_env(
            target,
            None,
            expected_exe_name,
            appdata.as_deref(),
            localappdata.as_deref(),
        )
        .is_err()
        {
            return false;
        }
        let norm = normalize_windows_path(target);
        if self
            .entries
            .iter()
            .any(|e| normalize_windows_path(Path::new(&e.path)) == norm)
        {
            return false;
        }
        self.entries.push(PendingDeleteEntry {
            path: target.to_string_lossy().to_string(),
            expected_exe_name: expected_exe_name.to_string(),
            added_at_unix: unix_now_secs(),
        });
        true
    }

    /// Attempts to delete all queued entries, skipping any currently active `protected_paths`.
    /// Removes entries that were deleted, no longer exist, or permanently fail safety checks.
    pub fn drain_and_cleanup(&mut self, protected_paths: &[PathBuf]) -> CleanupReport {
        let mut report = CleanupReport::default();
        let mut kept = Vec::with_capacity(self.entries.len());

        for entry in std::mem::take(&mut self.entries) {
            let p = PathBuf::from(&entry.path);
            if protected_paths.iter().any(|prot| is_same_path(&p, prot)) {
                // Keep protected path untouched (do not delete active binary)
                continue;
            }
            match safe_delete_exe_with_retries(&p, None, &entry.expected_exe_name) {
                DeleteOutcome::Deleted => {
                    report.deleted.push(p);
                }
                DeleteOutcome::AlreadyGone => {
                    report.pruned_missing += 1;
                }
                DeleteOutcome::Skipped(_) => {
                    // Permanently unsafe (e.g. dev build or directory) — drop from queue
                    report.pruned_missing += 1;
                }
                DeleteOutcome::Locked { path, error } => {
                    report.remaining.push((path, error));
                    kept.push(entry);
                }
            }
        }

        self.entries = kept;
        report
    }
}

/// Convenience helper: appends `target` to the default persistent `pending_delete` queue.
pub fn enqueue_pending_delete(target: &Path, expected_exe_name: &str) -> Result<bool, String> {
    let path = PendingDeleteQueue::default_path();
    let mut queue = PendingDeleteQueue::load_from(&path);
    let added = queue.push(target, expected_exe_name);
    if added {
        queue.save_to(&path)?;
    }
    Ok(added)
}

/// Convenience helper: drains the default persistent `pending_delete` queue on startup.
pub fn drain_default_pending_delete(protected_paths: &[PathBuf]) -> CleanupReport {
    let path = PendingDeleteQueue::default_path();
    if !path.exists() {
        return CleanupReport::default();
    }
    let mut queue = PendingDeleteQueue::load_from(&path);
    let before = queue.entries.len();
    let report = queue.drain_and_cleanup(protected_paths);
    if queue.entries.len() != before {
        let _ = queue.save_to(&path);
    }
    report
}

// ---------------------------------------------------------------------------
// Command-line parsing & rewriting (HKCU\...\Run & monopress context menu)
// ---------------------------------------------------------------------------

/// Splits a Windows registry command line into `(exe_path, trailing_args_with_leading_space)`.
/// Handles quoted paths with spaces/Cyrillic and unquoted paths containing `.exe`.
pub fn split_command_exe_and_args(raw: &str) -> Option<(PathBuf, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(after_open_quote) = trimmed.strip_prefix('"') {
        let close_idx = after_open_quote.find('"')?;
        let exe_part = after_open_quote[..close_idx].trim();
        if exe_part.is_empty() {
            return None;
        }
        let rest = &after_open_quote[close_idx + 1..];
        return Some((PathBuf::from(exe_part), rest.to_string()));
    }

    // Unquoted path: scan ASCII `.exe` boundary first so spaces before `.exe` stay intact
    if let Some(pos) = trimmed
        .as_bytes()
        .windows(4)
        .position(|w| w.eq_ignore_ascii_case(b".exe"))
    {
        let end = pos + 4;
        let exe_part = trimmed[..end].trim();
        let rest = &trimmed[end..];
        if !exe_part.is_empty() {
            return Some((PathBuf::from(exe_part), rest.to_string()));
        }
    }

    // Fallback: split on first whitespace
    if let Some(ws) = trimmed.find(char::is_whitespace) {
        Some((PathBuf::from(&trimmed[..ws]), trimmed[ws..].to_string()))
    } else {
        Some((PathBuf::from(trimmed), String::new()))
    }
}

/// Rewrites the executable portion of a Windows command line to `new_exe` (properly quoted),
/// preserving all trailing arguments verbatim (e.g. `--minimized`, `--tray`, `"%1"`).
///
/// If `only_if_matches_old` is `Some(old_path)`, returns `None` unless the existing command's
/// executable points to `old_path` (via `is_same_path`).
pub fn rewrite_command_exe_path(
    raw_cmd: &str,
    only_if_matches_old: Option<&Path>,
    new_exe: &Path,
) -> Option<String> {
    let (existing_exe, trailing_args) = split_command_exe_and_args(raw_cmd)?;
    if let Some(old_p) = only_if_matches_old {
        if !is_same_path(&existing_exe, old_p) {
            return None;
        }
    }
    let clean_new = new_exe.to_string_lossy();
    let clean_new = clean_new.strip_prefix(r"\\?\").unwrap_or(&clean_new);
    if trailing_args.is_empty() {
        Some(format!("\"{}\"", clean_new))
    } else if trailing_args.starts_with(char::is_whitespace) {
        Some(format!("\"{}\"{}", clean_new, trailing_args))
    } else {
        Some(format!("\"{}\" {}", clean_new, trailing_args))
    }
}

/// Updates `HKCU\Software\Classes\SystemFileAssociations\.<ext>\shell\monopress`
/// when registered and pointing to `old_path`, preserving existing command arguments (`"%1"`, etc.)
/// and updating the `Icon` registry value to `"<new_path>",0`.
pub fn update_monopress_context_menu_if_matches(
    old_path: &Path,
    new_path: &Path,
) -> Result<bool, String> {
    let mut updated_any = false;
    let new_clean = new_path.to_string_lossy();
    let new_clean = new_clean.strip_prefix(r"\\?\").unwrap_or(&new_clean);
    let icon_val = format!("\"{}\",0", new_clean);

    for ext in MONOPRESS_EXTENSIONS {
        let base_key = format!(
            "Software\\Classes\\SystemFileAssociations\\.{}\\shell\\monopress",
            ext
        );
        let cmd_key = format!("{}\\command", base_key);
        let Some(existing_cmd) = read_hkcu_sz(&cmd_key, None) else {
            continue;
        };
        let Some(rewritten) =
            rewrite_command_exe_path(&existing_cmd, Some(old_path), new_path)
        else {
            continue;
        };
        write_hkcu_sz(&cmd_key, None, &rewritten)?;
        write_hkcu_sz(&base_key, Some("Icon"), &icon_val)?;
        updated_any = true;
    }

    Ok(updated_any)
}

fn read_hkcu_sz(subkey: &str, value_name: Option<&str>) -> Option<String> {
    unsafe {
        let subkey_w = to_wide(subkey);
        let mut hkey = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let name_w = value_name.map(to_wide);
        let name_ptr = name_w.as_ref().map(|v| v.as_ptr()).unwrap_or(null());
        let mut data_len: u32 = 0;
        let rc = RegQueryValueExW(hkey, name_ptr, null_mut(), null_mut(), null_mut(), &mut data_len);
        if rc != 0 || data_len < 2 {
            RegCloseKey(hkey);
            return None;
        }
        let mut wide = vec![0u16; (data_len as usize).div_ceil(2)];
        let rc2 = RegQueryValueExW(
            hkey,
            name_ptr,
            null_mut(),
            null_mut(),
            wide.as_mut_ptr() as *mut u8,
            &mut data_len,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return None;
        }
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }
}

fn write_hkcu_sz(subkey: &str, value_name: Option<&str>, data: &str) -> Result<(), String> {
    unsafe {
        let subkey_w = to_wide(subkey);
        let mut hkey = null_mut();
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if rc != 0 {
            return Err(format!("RegOpenKeyExW({}) failed: {}", subkey, rc));
        }
        let name_w = value_name.map(to_wide);
        let name_ptr = name_w.as_ref().map(|v| v.as_ptr()).unwrap_or(null());
        let data_w = to_wide(data);
        let rc2 = RegSetValueExW(
            hkey,
            name_ptr,
            0,
            REG_SZ,
            data_w.as_ptr() as *const u8,
            (data_w.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return Err(format!("RegSetValueExW({}) failed: {}", subkey, rc2));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_path_guard_handles_case_prefix_and_distinct_paths() {
        assert!(is_same_path(
            Path::new(r"C:\Users\Test\AppData\Local\mono\bin\monomix.exe"),
            Path::new(r"\\?\c:\users\test\appdata\local\mono\bin\MONOMIX.EXE"),
        ));
        assert!(is_same_path(
            Path::new(r"C:/Tools/mono/./monobar.exe"),
            Path::new(r"C:\Tools\mono\sub\..\monobar.exe"),
        ));
        assert!(!is_same_path(
            Path::new(r"C:\Downloads\monomix.exe"),
            Path::new(r"C:\Users\Test\AppData\Local\mono\bin\monomix.exe"),
        ));
    }

    #[test]
    fn delete_safety_filter_allows_ext_and_blocks_protected_and_dev_paths() {
        let appdata = Path::new(r"C:\Users\kys\AppData\Roaming");
        let localappdata = Path::new(r"C:\Users\kys\AppData\Local");
        let managed = Path::new(r"C:\Users\kys\AppData\Local\mono\bin\monomix.exe");

        // Regular external copy in Downloads -> allowed
        assert_eq!(
            check_delete_safety_with_env(
                Path::new(r"C:\Users\kys\Downloads\monomix.exe"),
                Some(managed),
                "monomix.exe",
                Some(appdata),
                Some(localappdata),
            ),
            Ok(())
        );

        // Same path as new managed binary -> blocked
        assert_eq!(
            check_delete_safety_with_env(
                Path::new(r"\\?\C:\Users\kys\AppData\Local\mono\bin\MONOMIX.EXE"),
                Some(managed),
                "monomix.exe",
                Some(appdata),
                Some(localappdata),
            ),
            Err(DeleteSkipReason::SamePath)
        );

        // Anything inside %APPDATA% -> blocked
        assert_eq!(
            check_delete_safety_with_env(
                Path::new(r"C:\Users\kys\AppData\Roaming\monomix\monomix.exe"),
                Some(managed),
                "monomix.exe",
                Some(appdata),
                Some(localappdata),
            ),
            Err(DeleteSkipReason::ProtectedDataDir)
        );

        // Per-app data dir inside %LOCALAPPDATA% -> blocked
        assert_eq!(
            check_delete_safety_with_env(
                Path::new(r"C:\Users\kys\AppData\Local\monovpn\monovpn.exe"),
                Some(Path::new(r"C:\Users\kys\AppData\Local\mono\bin\monovpn.exe")),
                "monovpn.exe",
                Some(appdata),
                Some(localappdata),
            ),
            Err(DeleteSkipReason::ProtectedDataDir)
        );

        // Wrong filename -> blocked
        assert_eq!(
            check_delete_safety_with_env(
                Path::new(r"C:\Users\kys\Downloads\other.exe"),
                Some(managed),
                "monomix.exe",
                Some(appdata),
                Some(localappdata),
            ),
            Err(DeleteSkipReason::FilenameMismatch)
        );

        // Dev builds (debug, release, and target-triple release) -> blocked
        for dev in [
            r"C:\work\monomix\target\debug\monomix.exe",
            r"C:\work\monomix\target\release\monomix.exe",
            r"C:\work\monomix\target\x86_64-pc-windows-msvc\release\monomix.exe",
        ] {
            assert_eq!(
                check_delete_safety_with_env(
                    Path::new(dev),
                    Some(managed),
                    "monomix.exe",
                    Some(appdata),
                    Some(localappdata),
                ),
                Err(DeleteSkipReason::DevBuildSkipped),
                "Expected dev build guard to block {}",
                dev
            );
        }

        // Real directory named monomix.exe -> blocked by symlink_metadata check
        let tmp_root =
            std::env::temp_dir().join(format!("mono_replace_dir_test_{}", std::process::id()));
        let fake_dir = tmp_root.join("monomix.exe");
        let _ = fs::create_dir_all(&fake_dir);
        let outcome = safe_delete_exe_with_retries(&fake_dir, Some(managed), "monomix.exe");
        assert_eq!(
            outcome,
            DeleteOutcome::Skipped(DeleteSkipReason::NotRegularFile)
        );
        assert!(fake_dir.is_dir());
        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn rewrites_autostart_and_context_menu_commands_preserving_args_and_cyrillic() {
        let old_exe = Path::new(r"C:\Мои файлы\My Tools\monomix.exe");
        let new_exe = Path::new(r"C:\Users\Иван\AppData\Local\mono\bin\monomix.exe");

        // Quoted autostart with spaces + Cyrillic + multiple args
        let rewritten = rewrite_command_exe_path(
            r#""C:\Мои файлы\My Tools\monomix.exe" --minimized --tray"#,
            Some(old_exe),
            new_exe,
        );
        assert_eq!(
            rewritten.as_deref(),
            Some(r#""C:\Users\Иван\AppData\Local\mono\bin\monomix.exe" --minimized --tray"#)
        );

        // Unquoted path with spaces before `.exe`
        let rewritten_unquoted = rewrite_command_exe_path(
            r"C:\Мои файлы\My Tools\monomix.exe --minimized",
            Some(old_exe),
            new_exe,
        );
        assert_eq!(
            rewritten_unquoted.as_deref(),
            Some(r#""C:\Users\Иван\AppData\Local\mono\bin\monomix.exe" --minimized"#)
        );

        // Explorer context menu for monopress with "%1"
        let old_press = Path::new(r"D:\Загрузки\Папка 1\monopress.exe");
        let new_press = Path::new(r"C:\Users\Иван\AppData\Local\mono\bin\monopress.exe");
        let rewritten_ctx = rewrite_command_exe_path(
            r#""D:\Загрузки\Папка 1\monopress.exe" "%1""#,
            Some(old_press),
            new_press,
        );
        assert_eq!(
            rewritten_ctx.as_deref(),
            Some(r#""C:\Users\Иван\AppData\Local\mono\bin\monopress.exe" "%1""#)
        );

        // Different path does NOT match when `only_if_matches_old` is set
        let skipped = rewrite_command_exe_path(
            r#""C:\Other\monopress.exe" "%1""#,
            Some(old_press),
            new_press,
        );
        assert_eq!(skipped, None);
    }

    #[test]
    fn pending_delete_queue_deduplicates_serializes_and_prunes() {
        let dir =
            std::env::temp_dir().join(format!("mono_pending_q_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let queue_file = dir.join("pending_delete.json");

        let real_old = dir.join("monobar.exe");
        let missing_old = dir.join("monomix.exe");
        let protected_active = dir.join("monoled.exe");
        fs::write(&real_old, b"MZ\x90\x00old").unwrap();
        fs::write(&protected_active, b"MZ\x90\x00active").unwrap();

        let mut q = PendingDeleteQueue::default();
        assert!(q.push(&real_old, "monobar.exe"));
        // Duplicate with different casing/prefix must be ignored
        let dup = PathBuf::from(format!(r"\\?\{}", real_old.to_string_lossy().to_uppercase()));
        assert!(!q.push(&dup, "monobar.exe"));
        assert!(q.push(&missing_old, "monomix.exe"));
        assert!(q.push(&protected_active, "monoled.exe"));
        // Dev build must be rejected from queue
        assert!(!q.push(
            Path::new(r"C:\repo\target\release\monobar.exe"),
            "monobar.exe"
        ));
        assert_eq!(q.entries.len(), 3);

        q.save_to(&queue_file).unwrap();
        let mut loaded = PendingDeleteQueue::load_from(&queue_file);
        assert_eq!(loaded.entries.len(), 3);

        let report = loaded.drain_and_cleanup(std::slice::from_ref(&protected_active));
        assert_eq!(report.deleted.len(), 1);
        assert!(!real_old.exists());
        assert_eq!(report.pruned_missing, 1);
        assert!(protected_active.exists());
        assert!(loaded.entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
