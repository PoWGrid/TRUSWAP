pub mod types;
pub use types::{stop_active_qr_scanner, CameraFacing, ScannerHandle};

#[cfg(target_os = "android")]
pub mod device;
#[cfg(target_os = "android")]
pub mod frames;
#[cfg(target_os = "android")]
pub mod loop_runner;
#[cfg(target_os = "android")]
pub mod qr_worker;
#[cfg(target_os = "android")]
pub mod session;

#[cfg(target_os = "android")]
#[link(name = "camera2ndk")]
#[link(name = "mediandk")]
extern "C" {}

#[cfg(target_os = "android")]
pub fn start_qr_scanner<FCode, FFrame, FErr>(
    facing: CameraFacing,
    on_code: FCode,
    on_frame: FFrame,
    on_error: FErr,
) -> Result<ScannerHandle, String>
where
    FCode: Fn(String) + Send + Sync + 'static,
    FFrame: Fn(String) + Send + Sync + 'static,
    FErr: Fn(String) + Send + Sync + 'static,
{
    if !crate::android::ensure_camera_permission() {
        return Err("Camera permission required — allow camera access and tap Retry.".into());
    }

    let stop_signal = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_signal_thread = stop_signal.clone();

    std::thread::Builder::new()
        .name("tru-camera-scan".into())
        .spawn(move || {
            loop_runner::run_camera_loop(facing, stop_signal_thread, on_code, on_frame, on_error);
        })
        .map_err(|e| format!("Failed to spawn camera thread: {}", e))?;

    Ok(ScannerHandle::new(stop_signal))
}

#[cfg(target_os = "android")]
pub fn set_zoom(_zoom: f32) {
    // Zoom feature intentionally omitted per user request:
    // Natural 100% optical sensor FOV is preserved for maximum light, zero digital noise, and crystal clarity.
}

#[cfg(not(target_os = "android"))]
pub fn start_qr_scanner<FCode, FFrame, FErr>(
    _facing: CameraFacing,
    _on_code: FCode,
    _on_frame: FFrame,
    _on_error: FErr,
) -> Result<ScannerHandle, String>
where
    FCode: Fn(String) + Send + Sync + 'static,
    FFrame: Fn(String) + Send + Sync + 'static,
    FErr: Fn(String) + Send + Sync + 'static,
{
    Err("Native NDK Camera is only available on Android".into())
}

#[cfg(not(target_os = "android"))]
pub fn set_zoom(_zoom: f32) {}
