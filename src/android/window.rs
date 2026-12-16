/// Dynamically enables or disables WindowManager.LayoutParams.FLAG_SECURE (0x00002000)
/// on the Android Dialog and Activity windows via the UI thread to protect sensitive screens.
#[cfg(target_os = "android")]
pub fn set_secure_flag(enable: bool) -> bool {
    super::webview::apply_secure_flag_ui(enable).unwrap_or(false)
}

#[cfg(not(target_os = "android"))]
pub fn set_secure_flag(_enable: bool) -> bool {
    false
}

