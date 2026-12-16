# 3. Android Mobile Setup

## Package & JNI Runtime Architecture

The Android build compiles TRUSWAP into `libtruswap.so` under application package `com.powgrid.truswap`.

- **UI Surface:** An embedded Android WebView connects to the in-process loopback Axum server (`http://127.0.0.1:<port>`) after displaying a native splash page (`src/android/splash.rs`).
- **Single-Instance Daemon Reuse (`OnceLock<AndroidNodeHandle>`):** `src/android/lifecycle.rs` stores the running daemon handle (`port`, network profile, `launch_token`) inside a process-wide `OnceLock`. When Android recreates `NativeActivity` (screen rotation or resume from background), `decide_android_node_reuse` reattaches the WebView to the live loopback server instead of launching a duplicate `SwapEngine`, issuing a fresh single-use `ANDROID_EPHEMERAL_LAUNCH_TOKEN` (`issue_android_launch_token`) for `?init_token=` while also preserving the WebView's `HttpOnly` `truswap_auth` cookie.
- **Dynamic Client Extensions:** Pure Java helper bytecode (`tru_chrome_client.dex`, compiled from `src/TruChromeClient.java` via `d8 --release --min-api 26` and packaged as `classes.dex` with `android:hasCode="true"`) is loaded once per process under `TRUCHROME_LOAD_LOCK` via the APK `ClassLoader` first (with `dalvik/system/InMemoryDexClassLoader` fallback) and cached in `TRUCHROME_CLASS` (`OnceLock`) for `TruChromeClient`, `LoopbackWebViewClient`, `PickerFragment`, UI-thread clipboard/camera helpers, and `AndroidKeyStore` bindings (`Cargo.toml` specifies `min_sdk_version = 26`, Android 8.0+).
- **Hardware Bridges:** Native JNI bindings connect Rust directly to `AndroidKeyStore` (`src/android/keystore.rs`), Android Clipboard (`src/android/clipboard.rs`), Wake/Power locks (`src/android/power.rs`), and `camera2ndk` (`src/ndk_camera/`).

## Installation & Launch

Install the APK via ADB (`adb install -r truswap.apk`) or on-device package installer, then launch `com.powgrid.truswap/android.app.NativeActivity`:

```bash
adb install -r truswap.apk
adb shell am start -n com.powgrid.truswap/android.app.NativeActivity
```

<div class="doc-alert doc-alert-warning">
<div class="doc-alert-title">Upgrading From Older Debug-Signed APKs</div>
<code>v1.3.0</code> is signed with the production PoWGrid release keystore (v2/v3 signing). Because earlier <code>v1.1.x</code> builds used the Android Debug key, an in-place <code>adb install -r</code> over <code>v1.1.x</code> fails with <code>INSTALL_FAILED_UPDATE_INCOMPATIBLE</code>. Back up your 12- or 24-word BIP-39 mnemonic first, run <code>adb uninstall com.powgrid.truswap</code>, install <code>v1.3.0</code>, and restore your seed phrase inside the app.
</div>

<div class="doc-alert doc-alert-info">
<div class="doc-alert-title">App Sandbox Storage</div>
Vault data and swap state are stored inside Android's private internal application data directory (`internalDataPath`).
</div>

## Screen Protection & Backup Rules

- **`FLAG_SECURE` Control:** Opening any key-export tab, opening the seed-import modal, or calling `GET /api/vault/export` automatically activates `FLAG_SECURE` via `POST /api/vault/secure_flag` (and clears it again when closing sensitive views). Native code (`src/android/window.rs` -> `webview::apply_secure_flag_ui`) dispatches `setWindowSecureFlag` across the Activity and Dialog windows on the UI thread to block screenshots, screen recording, and task-switcher thumbnails.
- **Non-Transferable Keystore (`allowBackup="false"` & `dataExtractionRules`):** The release packaging script (`build_apk.sh`) sets `android:hasCode="true"`, `android:allowBackup="false"`, `android:dataExtractionRules="@xml/data_extraction_rules"`, and `android:networkSecurityConfig="@xml/network_security_config"` on `<application>`, and release builds (`cfg!(not(debug_assertions))`) ignore non-production network-switching launch Intent extras. The vault master key is sealed inside `AndroidKeyStore` (`truswap_hw_master_key`), so standard backups or device-to-device transfers cannot extract or transfer keystore keys — always back up your 12- or 24-word BIP-39 mnemonic before uninstalling or clearing app data.
