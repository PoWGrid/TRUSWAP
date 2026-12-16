/// Handle describing the running in-process TRUSWAP daemon on Android so Activity recreations
/// reuse the existing loopback HTTP/WebSocket server instead of spawning a duplicate `SwapEngine`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidNodeHandle {
    pub port: u16,
    pub is_testnet: bool,
    pub launch_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AndroidNodeReuseDecision {
    StartFresh,
    ReuseExisting {
        app_url: String,
        port: u16,
        network_mismatch: bool,
    },
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
static ANDROID_NODE: std::sync::OnceLock<AndroidNodeHandle> = std::sync::OnceLock::new();

/// Decides whether `ANativeActivity_onCreate` should start a fresh background engine or attach
/// the recreated Activity's WebView to the singleton daemon already running in this process.
pub fn decide_android_node_reuse(
    existing: Option<&AndroidNodeHandle>,
    requested_testnet: bool,
) -> AndroidNodeReuseDecision {
    match existing {
        Some(handle) => AndroidNodeReuseDecision::ReuseExisting {
            app_url: format!(
                "http://127.0.0.1:{}/?init_token={}",
                handle.port, handle.launch_token
            ),
            port: handle.port,
            network_mismatch: handle.is_testnet != requested_testnet,
        },
        None => AndroidNodeReuseDecision::StartFresh,
    }
}

#[cfg(target_os = "android")]
use std::ffi::CStr;
#[cfg(target_os = "android")]
use std::os::raw::c_void;
#[cfg(target_os = "android")]
use std::path::PathBuf;

#[cfg(target_os = "android")]
use super::context::{android_log, clear_global_android_refs_for, set_global_context};
#[cfg(target_os = "android")]
use super::power::{acquire_native_wake_lock, request_battery_optimization_exemption};
#[cfg(target_os = "android")]
use super::webview::setup_inapp_webview;

#[cfg(target_os = "android")]
unsafe extern "C" fn on_native_window_created(
    _activity: *mut ndk_sys::ANativeActivity,
    _window: *mut ndk_sys::ANativeWindow,
) {
    android_log("ANativeWindow created - Activity window active");
}

#[cfg(target_os = "android")]
unsafe extern "C" fn on_pause(_activity: *mut ndk_sys::ANativeActivity) {
    crate::ndk_camera::stop_active_qr_scanner();
    android_log("ANativeActivity paused; stopped any active NDK camera QR scanner");
}

#[cfg(target_os = "android")]
unsafe extern "C" fn on_stop(_activity: *mut ndk_sys::ANativeActivity) {
    crate::ndk_camera::stop_active_qr_scanner();
    android_log("ANativeActivity stopped; ensured NDK camera QR scanner is released");
}

#[cfg(target_os = "android")]
unsafe extern "C" fn on_destroy(activity: *mut ndk_sys::ANativeActivity) {
    crate::ndk_camera::stop_active_qr_scanner();
    if !activity.is_null() && !(*activity).env.is_null() {
        let mut unowned = jni::EnvUnowned::from_raw((*activity).env as *mut _);
        let _ = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
            super::context::destroy_dialog_and_webview_for(env, activity as usize);
            Ok(())
        });
    }
    clear_global_android_refs_for(activity as usize);
    android_log("ANativeActivity destroyed; stopped scanner, dismissed dialog/webview, and cleared activity JNI refs");
}

#[cfg(target_os = "android")]
/// Reads a boolean extra from an Android `Intent`, optionally removing it so
/// subsequent Activity recreations do not re-trigger one-shot actions.
fn read_intent_bool_extra(
    env: &mut jni::Env,
    intent_obj: &jni::objects::JObject,
    key_name: &str,
    remove_after_read: bool,
) -> Result<Option<bool>, jni::errors::Error> {
    if intent_obj.is_null() {
        return Ok(None);
    }
    let key = env.new_string(key_name)?;
    let key_obj: jni::objects::JObject = key.into();
    let has = env.call_method(
        intent_obj,
        jni::jni_str!("hasExtra"),
        jni::jni_sig!("(Ljava/lang/String;)Z"),
        &[jni::objects::JValue::Object(&key_obj)],
    )?;
    if !has.z()? {
        return Ok(None);
    }
    let val = env.call_method(
        intent_obj,
        jni::jni_str!("getBooleanExtra"),
        jni::jni_sig!("(Ljava/lang/String;Z)Z"),
        &[
            jni::objects::JValue::Object(&key_obj),
            jni::objects::JValue::Bool(true),
        ],
    )?;
    let result = val.z()?;
    if remove_after_read {
        let _ = env.call_method(
            intent_obj,
            jni::jni_str!("removeExtra"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[jni::objects::JValue::Object(&key_obj)],
        )?;
    }
    Ok(Some(result))
}

/// Entry point invoked by Android `NativeActivity` on creation.
///
/// # Safety
/// `activity` must be a valid non-null `ANativeActivity` pointer provided by the Android runtime.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut ndk_sys::ANativeActivity,
    _saved_state: *mut c_void,
    _saved_state_size: usize,
) {
    android_log("TRUSWAP ANativeActivity_onCreate invoked");

    if !activity.is_null() {
        // Force window pixel format to 32-bit RGBA_8888 (1) so SurfaceView and WebView composite correctly
        ndk_sys::ANativeActivity_setWindowFormat(activity, 1);
        // Keep screen awake at native window level (AWINDOW_FLAG_KEEP_SCREEN_ON = 0x80)
        ndk_sys::ANativeActivity_setWindowFlags(activity, 0x00000080, 0);

        let callbacks = (*activity).callbacks;
        if !callbacks.is_null() {
            (*callbacks).onPause = Some(on_pause);
            (*callbacks).onStop = Some(on_stop);
            (*callbacks).onDestroy = Some(on_destroy);
            (*callbacks).onNativeWindowCreated = Some(on_native_window_created);
        }

        // Get internal data storage path for Android sandbox isolation
        let data_dir = if !(*activity).internalDataPath.is_null() {
            let cstr = CStr::from_ptr((*activity).internalDataPath);
            cstr.to_str().unwrap_or("./data").to_string()
        } else {
            "./data".to_string()
        };

        android_log(&format!("TRUSWAP internal data directory: {}", data_dir));

        let mut unowned = jni::EnvUnowned::from_raw((*activity).env as *mut _);

        // Initialize Global Context for native services and acquire background WakeLock
        let vm_raw = (*activity).vm;
        let _ = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
            let activity_obj = jni::objects::JObject::from_raw(env, (*activity).clazz as *mut _);
            if let Ok(global_ref) = env.new_global_ref(&activity_obj) {
                let jvm = unsafe { jni::JavaVM::from_raw(vm_raw as *mut _) };
                set_global_context(activity as usize, jvm, global_ref);
            }

            // Acquire native PARTIAL_WAKE_LOCK to prevent Android Doze Mode CPU suspension
            acquire_native_wake_lock(env, &activity_obj);

            // Request Battery Optimization Exemption for 24/7 background swap safety
            request_battery_optimization_exemption(env, &activity_obj);

            super::webview::clear_pending_jni_exception(env);
            Ok(())
        });

        // Detect testnet / mainnet preference and one-shot dev reset flags from Intent extras
        // strictly in debug builds BEFORE starting or reusing the process-wide background daemon.
        let allow_dev_flags = cfg!(debug_assertions);
        let (intent_testnet, should_reset_blocks) = if allow_dev_flags {
            let intent_flags = unowned.with_env(|env| -> Result<(Option<bool>, bool), jni::errors::Error> {
                let res = (|| -> Result<(Option<bool>, bool), jni::errors::Error> {
                    let activity_obj = jni::objects::JObject::from_raw(env, (*activity).clazz as *mut _);
                    let intent_val = env.call_method(
                        &activity_obj,
                        jni::jni_str!("getIntent"),
                        jni::jni_sig!("()Landroid/content/Intent;"),
                        &[],
                    )?;
                    let intent_obj = intent_val.l()?;
                    let testnet = read_intent_bool_extra(env, &intent_obj, "testnet", false)?;
                    let reset_blocks =
                        read_intent_bool_extra(env, &intent_obj, "reset_blocks", true)?.unwrap_or(false);
                    Ok((testnet, reset_blocks))
                })();
                if res.is_err() {
                    super::webview::clear_pending_jni_exception(env);
                }
                res
            });
            match intent_flags.into_outcome() {
                jni::Outcome::Ok((t, r)) => (t, r),
                _ => (None, false),
            }
        } else {
            (None, false)
        };

        let testnet_marker = PathBuf::from(&data_dir).join(".testnet");
        let mainnet_marker = PathBuf::from(&data_dir).join(".mainnet");
        let is_testnet = if allow_dev_flags {
            match intent_testnet {
                Some(true) => {
                    let _ = std::fs::create_dir_all(&data_dir);
                    let _ = std::fs::File::create(&testnet_marker);
                    let _ = std::fs::remove_file(&mainnet_marker);
                    android_log("Network mode set to TESTNET via Intent extra (--ez testnet true)");
                    true
                }
                Some(false) => {
                    let _ = std::fs::create_dir_all(&data_dir);
                    let _ = std::fs::File::create(&mainnet_marker);
                    let _ = std::fs::remove_file(&testnet_marker);
                    android_log("Network mode set to MAINNET via Intent extra (--ez testnet false)");
                    false
                }
                None => testnet_marker.exists(),
            }
        } else {
            let _ = (testnet_marker, mainnet_marker);
            false
        };

        // Guard against Activity recreation spawning a duplicate Tokio runtime / SwapEngine
        if let AndroidNodeReuseDecision::ReuseExisting {
            app_url: _,
            port,
            network_mismatch,
        } = decide_android_node_reuse(ANDROID_NODE.get(), is_testnet)
        {
            let active_testnet = if network_mismatch { !is_testnet } else { is_testnet };
            android_log(&format!(
                "Reusing already-running TRUSWAP background engine on port {} (testnet={})",
                port, active_testnet
            ));
            if network_mismatch {
                android_log("WARNING: Requested testnet flag differs from already-running background engine; force-stop app to switch networks.");
            }
            let fresh_launch_token = super::context::issue_android_launch_token();
            let fresh_url = format!("http://127.0.0.1:{}/?init_token={}", port, fresh_launch_token);
            if let Err(e) = setup_inapp_webview(activity, &fresh_url) {
                android_log(&format!("Failed to setup in-app WebView: {:?}", e));
            }
            return;
        }

        // 1. Bind to private internal localhost loopback port (127.0.0.1:0 for dynamic free port)
        let std_listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(e) => {
                android_log(&format!("Failed to bind loopback listener: {:?}", e));
                return;
            }
        };

        let local_addr = match std_listener.local_addr() {
            Ok(a) => a,
            Err(e) => {
                android_log(&format!("Failed to get local addr: {:?}", e));
                return;
            }
        };

        let port = local_addr.port();
        let launch_token = hex::encode(rand::random::<[u8; 16]>());
        let app_url = format!("http://127.0.0.1:{}/?init_token={}", port, launch_token);
        android_log(&format!("Private internal loopback bound to port {}", port));

        // Set non-blocking BEFORE spawning or recording ANDROID_NODE so failures never poison OnceLock
        if let Err(e) = std_listener.set_nonblocking(true) {
            android_log(&format!("Failed to set nonblocking on listener: {:?}", e));
            return;
        }

        // 2. Spawn Tokio async runtime on dedicated OS background thread
        let data_dir_clone = data_dir.clone();
        let launch_token_clone = launch_token.clone();
        let spawn_res = std::thread::Builder::new()
            .name("truswap-engine".into())
            .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build();

            match rt {
                Ok(runtime) => {
                    runtime.block_on(async move {
                        android_log("Booting TRUSWAP background engine...");
                        let mut config = crate::config::Config::default();
                        let base_data_dir = PathBuf::from(&data_dir_clone);
                        let effective_data_dir = if is_testnet {
                            let td = base_data_dir.join("testnet");
                            let _ = std::fs::create_dir_all(&td);
                            td
                        } else {
                            base_data_dir
                        };
                        if should_reset_blocks {
                            for (filename, outcome) in
                                crate::tru_p2p::chain_cache::clear_cached_chain_files(&effective_data_dir)
                            {
                                match outcome {
                                    Ok(()) => android_log(&format!(
                                        "[TRU-PERSISTENCE] Removed cached {} in {} (preserving vault.dat & peers)",
                                        filename,
                                        effective_data_dir.display()
                                    )),
                                    Err(e) => android_log(&format!(
                                        "[TRU-PERSISTENCE] Failed to remove {} in {}: {}",
                                        filename,
                                        effective_data_dir.display(),
                                        e
                                    )),
                                }
                            }
                        }
                        config.bind_addr = format!("127.0.0.1:{}", port);
                        config.launch_token = Some(launch_token_clone);
                        config.set_testnet(is_testnet);
                        config.data_dir = effective_data_dir;
                        config.resync_from_genesis = false;

                        android_log(&format!(
                            "TRUSWAP configured for {} (chain_id={:?}) - Resync from genesis: false",
                            config.network_name(),
                            config.chain_id()
                        ));

                        match tokio::net::TcpListener::from_std(std_listener) {
                            Ok(tokio_listener) => {
                                if let Err(e) = crate::runner::run_node_with_listener(config, tokio_listener).await {
                                    android_log(&format!("TRUSWAP runtime error: {:?}", e));
                                }
                            }
                            Err(e) => {
                                android_log(&format!("Failed to convert std listener to tokio listener: {:?}", e));
                            }
                        }
                    });
                }
                Err(e) => {
                    android_log(&format!("Failed to build Tokio runtime: {:?}", e));
                }
            }
        });

        if let Err(e) = spawn_res {
            android_log(&format!("Failed to spawn TRUSWAP engine thread: {:?}", e));
            return;
        }
        let _ = ANDROID_NODE.set(AndroidNodeHandle {
            port,
            is_testnet,
            launch_token,
        });

        // 3. Mount in-app WebView directly inside the native activity on UI thread
        if let Err(e) = setup_inapp_webview(activity, &app_url) {
            android_log(&format!("Failed to setup in-app WebView: {:?}", e));
        }

        let _ = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
            super::webview::clear_pending_jni_exception(env);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{decide_android_node_reuse, AndroidNodeHandle, AndroidNodeReuseDecision};

    #[test]
    fn test_android_node_singleton_reuse_and_network_mismatch() {
        assert_eq!(
            decide_android_node_reuse(None, true),
            AndroidNodeReuseDecision::StartFresh
        );

        let handle = AndroidNodeHandle {
            port: 43253,
            is_testnet: true,
            launch_token: "tok123".to_string(),
        };

        assert_eq!(
            decide_android_node_reuse(Some(&handle), true),
            AndroidNodeReuseDecision::ReuseExisting {
                app_url: "http://127.0.0.1:43253/?init_token=tok123".to_string(),
                port: 43253,
                network_mismatch: false,
            }
        );

        assert_eq!(
            decide_android_node_reuse(Some(&handle), false),
            AndroidNodeReuseDecision::ReuseExisting {
                app_url: "http://127.0.0.1:43253/?init_token=tok123".to_string(),
                port: 43253,
                network_mismatch: true,
            }
        );
    }
}

