#[cfg(target_os = "android")]
pub mod clipboard;
#[cfg(target_os = "android")]
pub mod context;
#[cfg(target_os = "android")]
pub mod keystore;
#[cfg(target_os = "android")]
pub mod lifecycle;
#[cfg(target_os = "android")]
pub mod power;
#[cfg(target_os = "android")]
pub mod splash;
#[cfg(target_os = "android")]
pub mod webview;
pub mod window;

#[cfg(target_os = "android")]
pub use clipboard::{get_clipboard_text, open_browser_url, set_clipboard_text};
#[cfg(target_os = "android")]
pub use context::android_log;
#[cfg(target_os = "android")]
pub use keystore::{seal_key, unseal_key};
#[cfg(target_os = "android")]
pub use lifecycle::ANativeActivity_onCreate;
#[cfg(target_os = "android")]
pub use power::{acquire_native_wake_lock, ensure_camera_permission, request_battery_optimization_exemption};
#[cfg(target_os = "android")]
pub use webview::set_qr_scan_active;
pub use window::set_secure_flag;

// Non-Android fallback stubs
#[cfg(not(target_os = "android"))]
pub fn ensure_camera_permission() -> bool {
    true
}

#[cfg(not(target_os = "android"))]
pub fn set_qr_scan_active(_active: bool) {}

#[cfg(not(target_os = "android"))]
pub fn acquire_native_wake_lock() {}

#[cfg(not(target_os = "android"))]
pub fn request_battery_optimization_exemption() {}

#[cfg(not(target_os = "android"))]
pub fn get_clipboard_text() -> Option<String> {
    None
}

#[cfg(not(target_os = "android"))]
pub fn set_clipboard_text(_text: &str) -> bool {
    true
}

/// Normalize and validate an external HTTP/HTTPS URL before handing it to an OS
/// browser opener or Android VIEW intent. Rejects control characters,
/// whitespace, embedded credentials, backslashes, quotes, and oversized URLs.
pub fn sanitize_external_browser_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return None;
    }
    if trimmed.bytes().any(|b| {
        b.is_ascii_control()
            || b.is_ascii_whitespace()
            || matches!(b, b'\\' | b'"' | b'\'')
    }) {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.host_str()?;
    Some(parsed.to_string())
}

#[cfg(not(target_os = "android"))]
pub fn open_browser_url(url: &str) -> bool {
    let Some(safe_url) = sanitize_external_browser_url(url) else {
        return false;
    };
    #[cfg(target_os = "linux")]
    {
        return std::process::Command::new("xdg-open").arg(&safe_url).spawn().is_ok();
    }
    #[cfg(target_os = "macos")]
    {
        return std::process::Command::new("open").arg(&safe_url).spawn().is_ok();
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut core::ffi::c_void,
                lpOperation: *const u16,
                lpFile: *const u16,
                lpParameters: *const u16,
                lpDirectory: *const u16,
                nShowCmd: i32,
            ) -> isize;
        }

        let op: Vec<u16> = std::ffi::OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let file: Vec<u16> = std::ffi::OsStr::new(&safe_url)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // Native Win32 ShellExecuteW avoids cmd.exe metacharacter parsing (&, |, ^, %).
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            )
        };
        return rc > 32;
    }
    #[allow(unreachable_code)]
    false
}

#[cfg(not(target_os = "android"))]
pub fn android_log(_msg: &str) {}

#[cfg(not(target_os = "android"))]
pub fn seal_key(_key: &[u8; 32]) -> Result<Vec<u8>, String> {
    Err("AndroidKeyStore is only supported on Android".to_string())
}

#[cfg(not(target_os = "android"))]
pub fn unseal_key(_sealed_data: &[u8]) -> Result<[u8; 32], String> {
    Err("AndroidKeyStore is only supported on Android".to_string())
}

