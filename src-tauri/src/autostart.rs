//! Per-user autostart via HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Default OFF: the entry is only created when the user enables it in Settings (or the
//! persisted setting is true at launch, which re-points it at the current exe path).
//! BOSS_DETECTOR_NO_AUTOSTART=1 disables every registry write (used by automated tests).
//! Internal errors are English diagnostics (logged as-is); the shell wraps them with the
//! localized `i18n::err_autostart_update` message when they are shown to the user.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "BossDetector";

fn disabled_for_tests() -> bool {
    std::env::var("BOSS_DETECTOR_NO_AUTOSTART").map(|v| v == "1").unwrap_or(false)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_run_key(set: bool) -> Result<HKEY, String> {
    let sub = wide(RUN_KEY);
    let mut sam = KEY_QUERY_VALUE;
    if set {
        sam |= KEY_SET_VALUE;
    }
    let mut key = HKEY::default();
    let err = unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), Some(0), REG_SAM_FLAGS(sam.0), &mut key)
    };
    if err == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(format!("open autostart registry key failed (code {})", err.0))
    }
}

fn close(key: HKEY) {
    unsafe {
        let _ = RegCloseKey(key);
    }
}

fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("get executable path failed: {e}"))?;
    Ok(format!("\"{}\" --autostart", exe.display()))
}

/// Create/refresh the HKCU Run entry pointing at this executable with --autostart.
pub fn enable() -> Result<(), String> {
    if disabled_for_tests() {
        return Ok(());
    }
    let cmd = command_line()?;
    let key = open_run_key(true)?;
    let name = wide(VALUE_NAME);
    let data: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    let err = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
    close(key);
    if err == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("write autostart registry value failed (code {})", err.0))
    }
}

/// Remove our HKCU Run entry (missing value is fine).
pub fn disable() -> Result<(), String> {
    if disabled_for_tests() {
        return Ok(());
    }
    let key = open_run_key(true)?;
    let name = wide(VALUE_NAME);
    let err = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
    close(key);
    if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("delete autostart registry value failed (code {})", err.0))
    }
}

/// Reconcile the registry with the persisted setting. Called at startup and when the
/// user changes the autostart toggle. Never writes unless autostart is enabled.
pub fn apply(enabled: bool) -> Result<(), String> {
    if disabled_for_tests() {
        return Ok(());
    }
    if enabled {
        enable()
    } else {
        disable()
    }
}

/// Whether our Run value currently points at an executable with --autostart (diagnostics).
pub fn is_enabled() -> bool {
    let Ok(key) = open_run_key(false) else {
        return false;
    };
    let name = wide(VALUE_NAME);
    let mut ty = REG_VALUE_TYPE::default();
    let mut size: u32 = 0;
    let mut err = unsafe {
        RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, Some(&mut ty), None, Some(&mut size))
    };
    let mut enabled = false;
    if err == ERROR_SUCCESS && size > 0 {
        let mut buf = vec![0u16; (size as usize + 1) / 2 + 1];
        let mut cap = (buf.len() * 2) as u32;
        err = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut cap),
            )
        };
        if err == ERROR_SUCCESS {
            let used = (cap as usize / 2).min(buf.len());
            let s = String::from_utf16_lossy(&buf[..used]);
            enabled = s.to_ascii_lowercase().contains("--autostart");
        }
    }
    close(key);
    enabled
}
