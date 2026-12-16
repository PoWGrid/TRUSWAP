# 9. NDK Camera & Hardware

Android builds attempt WebView `navigator.mediaDevices.getUserMedia` first (granted via `TruChromeClient.onPermissionRequest` using `BarcodeDetector` / `jsQR`) and fall back automatically to a native Rust Camera2 NDK scanner (`src/ndk_camera/` using `camera2ndk` and `mediandk`) whenever WebRTC camera capture is unavailable.

## Camera Capture Pipeline (`src/ndk_camera/loop_runner.rs`)

1. **Permission & Threading:** Calls `ensure_camera_permission()` (dispatching `TruChromeClient.requestCameraPermission` on the Android UI thread), spawns a dedicated `tru-camera-scan` thread, opens the physical sensor via `ACameraManager_openCamera` (with up to 25 retry attempts at `250 ms` intervals if the camera HAL is busy), and maintains 100% optical FOV (`set_zoom` intentionally disables digital zoom).
2. **Resolution Selection & ImageReader:** Ranks supported YUV outputs preferring `1920x1080`, then `1280x720`, then intermediate resolutions with `1280x720 <= (w * h) <= 1920x1080`, falling back to `candidate_sizes.first().copied().unwrap_or((1280, 720))` without mutating reported dimensions (`AIMAGE_FORMAT_YUV_420_888`, buffer count `3`).
3. **Dual Frame Processing (`frames.rs`):** **Portrait Y-Plane Rotation (`rotate_y_plane_to_portrait`)** extracts raw luma (`Y`) samples into portrait orientation and pushes frames into a bounded `sync_channel(1)` queue feeding `tru-qr-worker`; **Live UI Preview (`convert_yuv_to_preview_rgb` & `encode_preview_jpeg`)** downsamples YUV420 2x to RGB and encodes JPEG at quality `72` (`data:image/jpeg;base64,...`) pushed to the WebView preview frame callback.

## Multi-Pass `rqrr` QR Decoder (`src/ndk_camera/qr_worker.rs`)

Each queued portrait luma frame runs through four deterministic decode passes until a non-empty QR payload matches:

| Pass | Input Transform | Target Scenario |
| --- | --- | --- |
| **1** | Center `720x720` 1:1 native pixel crop | Small/dense printed QR codes & `truq1:` addresses |
| **2** | Center `720x720` inverted luma (`255 - Y`) | Dark-mode OLED displays showing light-on-dark QR codes |
| **3** | `2x` subsampled full frame | Large / close-range QR codes (`15-30 cm`) |
| **4** | `2x` subsampled inverted full frame | Close-range dark-mode displays |

## Android System & Window Integration (`src/android/`)

| Module | Capability |
| --- | --- |
| `webview.rs` | Loads `TruChromeClient` via APK `ClassLoader` first (with `InMemoryDexClassLoader` fallback from `tru_chrome_client.dex`), attaches `TruChromeClient`, toggles QR scan state (`setQrScanActive`), and implements `apply_secure_flag_ui`. |
| `window.rs` | Exposes public `set_secure_flag(enable)` to control `FLAG_SECURE` (`0x00002000`) on Activity and Dialog windows. |
| `keystore.rs` | Invokes synchronized `sealKeyWithAndroidKeyStore` / `unsealKeyWithAndroidKeyStore` JNI methods inside Android Keystore. |
| `clipboard.rs` | Reads/writes clipboard text on the Android UI thread via `TruChromeClient.getClipboardText` / `setClipboardText` (marking Android 13+ secrets with `IS_SENSITIVE`) and implements `open_browser_url` via `ACTION_VIEW`. |
| `power.rs` | Manages Android wake/power behavior during active swap execution (guarding battery exemption prompt once per process) and dispatches camera permission requests on the UI thread. |
| `lifecycle.rs` | Configures native window flags, resolves `internalDataPath`, maintains the `OnceLock<AndroidNodeHandle>` singleton daemon, and launches the WebView. |
| `splash.rs` | Renders the inline boot progress splash HTML shown while local engines initialize. |
| `context.rs` | Holds process-global JNI context (`GLOBAL_CONTEXT`, `GLOBAL_WAKELOCK`, `GLOBAL_DIALOG_WINDOW`, `GLOBAL_DIALOG_WEBVIEW`), handles WebView detachment/cleanup, and exposes `android_log`. |
