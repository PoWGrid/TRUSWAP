#[cfg(target_os = "android")]
use jni::objects::{JObject, JValue};
#[cfg(target_os = "android")]
use jni::{jni_sig, jni_str, EnvUnowned};

#[cfg(target_os = "android")]
use super::context::android_log;
#[cfg(target_os = "android")]
use super::splash::build_splash_html;

#[cfg(target_os = "android")]
const DEX_BYTES: &[u8] = include_bytes!("../tru_chrome_client.dex");
#[cfg(target_os = "android")]
static TRUCHROME_CLASS: std::sync::OnceLock<(jni::JavaVM, jni::refs::Global<jni::objects::JObject<'static>>)> = std::sync::OnceLock::new();
#[cfg(target_os = "android")]
static TRUCHROME_LOAD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(target_os = "android")]
#[inline]
pub(super) fn clear_pending_jni_exception(env: &mut jni::Env) {
    if env.exception_check() {
        env.exception_clear();
    }
}

#[cfg(target_os = "android")]
pub fn set_qr_scan_active(active: bool) {
    let Some((jvm, cls_ref)) = TRUCHROME_CLASS.get() else {
        return;
    };
    let _: Result<(), jni::errors::Error> = jvm.attach_current_thread(|env: &mut jni::Env| {
        let jcls = env.as_cast::<jni::objects::JClass>(cls_ref.as_ref())?;
        let _ = env.call_static_method(&*jcls, jni_str!("setQrScanActive"), jni_sig!("(Z)V"), &[JValue::Bool(active)]);
        clear_pending_jni_exception(env);
        Ok(())
    });
}

#[cfg(target_os = "android")]
pub(crate) fn apply_secure_flag_ui(enable: bool) -> Option<bool> {
    let (jvm, cls_ref) = TRUCHROME_CLASS.get()?;
    let ok = jvm
        .attach_current_thread(|env: &mut jni::Env| -> Result<bool, jni::errors::Error> {
            let jcls = env.as_cast::<jni::objects::JClass>(cls_ref.as_ref())?;
            let ctx_entry = super::context::get_global_context();
            let dlg_entry = super::context::get_global_dialog_window();
            let null_act = JObject::null();
            let null_dlg = JObject::null();
            let act_obj: &JObject = ctx_entry
                .as_ref()
                .map(|e| e.1.as_ref())
                .unwrap_or(&null_act);
            let dlg_obj: &JObject = dlg_entry
                .as_ref()
                .map(|e| e.1.as_ref())
                .unwrap_or(&null_dlg);
            let res = env.call_static_method(
                &*jcls,
                jni_str!("setWindowSecureFlag"),
                jni_sig!("(Landroid/app/Activity;Landroid/view/Window;Z)Z"),
                &[
                    JValue::Object(act_obj),
                    JValue::Object(dlg_obj),
                    JValue::Bool(enable),
                ],
            )?;
            res.z()
        })
        .unwrap_or(false);
    if ok {
        if enable {
            android_log("FLAG_SECURE enabled on Android Windows via UI thread");
        } else {
            android_log("FLAG_SECURE cleared from Android Windows via UI thread");
        }
    } else {
        android_log(&format!("FLAG_SECURE UI dispatch failed (enable={})", enable));
    }
    Some(ok)
}

#[cfg(target_os = "android")]
pub(super) fn load_tru_chrome_client_class<'local>(
    env: &mut jni::Env<'local>,
    activity_obj: &JObject,
) -> Result<JObject<'local>, jni::errors::Error> {
    if let Some((_, cls_ref)) = TRUCHROME_CLASS.get() {
        return env.new_local_ref(cls_ref.as_ref());
    }
    let _guard = TRUCHROME_LOAD_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((_, cls_ref)) = TRUCHROME_CLASS.get() {
        return env.new_local_ref(cls_ref.as_ref());
    }

    let parent_loader = env
        .call_method(
            activity_obj,
            jni_str!("getClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    let cls_name: JObject = env.new_string("com.powgrid.truswap.TruChromeClient")?.into();

    // Prefer the APK's canonical classes.dex ClassLoader first (when hasCode=true),
    // falling back to InMemoryDexClassLoader only if not present in the parent loader.
    let loaded_from_parent = env
        .call_method(
            &parent_loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&cls_name)],
        )
        .and_then(|v| v.l());

    let cls_obj = match loaded_from_parent {
        Ok(cls) if !cls.is_null() => cls,
        _ => {
            clear_pending_jni_exception(env);
            let bb_cls = env.find_class(jni_str!("java/nio/ByteBuffer"))?;
            let ld_cls = env.find_class(jni_str!("dalvik/system/InMemoryDexClassLoader"))?;
            let dex_jbytes = env.byte_array_from_slice(DEX_BYTES)?;
            let buf_obj = env
                .call_static_method(
                    &bb_cls,
                    jni_str!("wrap"),
                    jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                    &[JValue::Object(&dex_jbytes)],
                )?
                .l()?;
            let dex_loader = env.new_object(
                &ld_cls,
                jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
                &[JValue::Object(&buf_obj), JValue::Object(&parent_loader)],
            )?;
            env.call_method(
                &dex_loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&cls_name)],
            )?
            .l()?
        }
    };

    if let (Ok(jvm), Ok(g_cls)) = (env.get_java_vm(), env.new_global_ref(&cls_obj)) {
        let _ = TRUCHROME_CLASS.set((jvm, g_cls));
    }
    if let Some((_, cls_ref)) = TRUCHROME_CLASS.get() {
        return env.new_local_ref(cls_ref.as_ref());
    }
    Ok(cls_obj)
}

#[cfg(target_os = "android")]
fn install_webchrome_client(
    env: &mut jni::Env,
    activity_obj: &JObject,
    webview: &JObject,
) -> bool {
    let ok = (|| -> jni::errors::Result<bool> {
        let cls_obj = load_tru_chrome_client_class(env, activity_obj)?;
        let jcls = env.as_cast::<jni::objects::JClass>(&cls_obj)?;
        if let Ok(wv_client) = env.call_static_method(
            &*jcls,
            jni_str!("createLoopbackWebViewClient"),
            jni_sig!("()Landroid/webkit/WebViewClient;"),
            &[],
        ).and_then(|v| v.l()) {
            let _ = env.call_method(
                webview,
                jni_str!("setWebViewClient"),
                jni_sig!("(Landroid/webkit/WebViewClient;)V"),
                &[JValue::Object(&wv_client)],
            );
            clear_pending_jni_exception(env);
        } else {
            clear_pending_jni_exception(env);
        }
        let custom_client = env.new_object(
            &*jcls,
            jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(activity_obj)],
        )?;
        env.call_method(
            webview,
            jni_str!("setWebChromeClient"),
            jni_sig!("(Landroid/webkit/WebChromeClient;)V"),
            &[JValue::Object(&custom_client)],
        )?;
        Ok(true)
    })().unwrap_or_else(|_| {
        clear_pending_jni_exception(env);
        false
    });
    if ok {
        android_log("Enhanced TruChromeClient installed successfully with file picker and camera permission support");
    }
    ok
}

#[cfg(target_os = "android")]
fn configure_web_settings(
    env: &mut jni::Env,
    webview: &JObject,
) -> Result<(), jni::errors::Error> {
    let settings = env.call_method(
        webview,
        jni_str!("getSettings"),
        jni_sig!("()Landroid/webkit/WebSettings;"),
        &[],
    )?.l()?;

    // Enable JavaScript, LocalStorage, Database, Viewport, Media Playback
    env.call_method(&settings, jni_str!("setJavaScriptEnabled"), jni_sig!("(Z)V"), &[JValue::Bool(true)])?;
    env.call_method(&settings, jni_str!("setDomStorageEnabled"), jni_sig!("(Z)V"), &[JValue::Bool(true)])?;
    env.call_method(&settings, jni_str!("setDatabaseEnabled"), jni_sig!("(Z)V"), &[JValue::Bool(true)])?;
    env.call_method(&settings, jni_str!("setUseWideViewPort"), jni_sig!("(Z)V"), &[JValue::Bool(true)])?;
    env.call_method(&settings, jni_str!("setLoadWithOverviewMode"), jni_sig!("(Z)V"), &[JValue::Bool(true)])?;
    // Harden WebView security: Disable local file & content scheme access
    env.call_method(&settings, jni_str!("setAllowFileAccess"), jni_sig!("(Z)V"), &[JValue::Bool(false)])?;
    env.call_method(&settings, jni_str!("setAllowContentAccess"), jni_sig!("(Z)V"), &[JValue::Bool(false)])?;
    let _ = env.call_method(&settings, jni_str!("setAllowFileAccessFromFileURLs"), jni_sig!("(Z)V"), &[JValue::Bool(false)]);
    clear_pending_jni_exception(env);
    let _ = env.call_method(&settings, jni_str!("setAllowUniversalAccessFromFileURLs"), jni_sig!("(Z)V"), &[JValue::Bool(false)]);
    clear_pending_jni_exception(env);
    env.call_method(&settings, jni_str!("setMediaPlaybackRequiresUserGesture"), jni_sig!("(Z)V"), &[JValue::Bool(false)])?;

    // Append TRUSWAP_APK token to User-Agent for reliable native app detection
    if let Ok(ua_val) = env.call_method(&settings, jni_str!("getUserAgentString"), jni_sig!("()Ljava/lang/String;"), &[]) {
        if let Ok(ua_obj) = ua_val.l() {
            if !ua_obj.is_null() {
                if let Ok(ua_str) = env.as_cast::<jni::objects::JString>(&ua_obj) {
                    if let Ok(base_ua) = ua_str.try_to_string(env) {
                        let custom_ua = format!(
                            concat!("{} TRUSWAP_APK/", env!("CARGO_PKG_VERSION")),
                            base_ua
                        );
                        if let Ok(custom_ua_jstr) = env.new_string(custom_ua) {
                            let custom_ua_obj: JObject = custom_ua_jstr.into();
                            let _ = env.call_method(
                                &settings,
                                jni_str!("setUserAgentString"),
                                jni_sig!("(Ljava/lang/String;)V"),
                                &[JValue::Object(&custom_ua_obj)],
                            );
                        }
                    }
                }
            }
        }
    }
    clear_pending_jni_exception(env);
    Ok(())
}

#[cfg(target_os = "android")]
fn mount_dialog(
    env: &mut jni::Env,
    activity_obj: &JObject,
    webview: &JObject,
    activity_ptr: usize,
) -> Result<(), jni::errors::Error> {
    let dialog_class = env.find_class(jni_str!("android/app/Dialog"))?;
    let dialog = env.new_object(
        &dialog_class,
        jni_sig!("(Landroid/content/Context;I)V"),
        &[JValue::Object(activity_obj), JValue::Int(0x01030007)],
    )?;

    let lp_class = env.find_class(jni_str!("android/view/ViewGroup$LayoutParams"))?;
    let lp = env.new_object(
        &lp_class,
        jni_sig!("(II)V"),
        &[JValue::Int(-1), JValue::Int(-1)],
    )?;

    env.call_method(
        &dialog,
        jni_str!("setContentView"),
        jni_sig!("(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V"),
        &[JValue::Object(webview), JValue::Object(&lp)],
    )?;

    env.call_method(&dialog, jni_str!("setCancelable"), jni_sig!("(Z)V"), &[JValue::Bool(false)])?;

    // Dismiss and detach any previous Dialog/WebView before mounting a replacement
    super::context::destroy_existing_dialog_and_webview(env);

    let d_win = env.call_method(&dialog, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?.l()?;
    if !d_win.is_null() {
        let _ = env.call_method(&d_win, jni_str!("addFlags"), jni_sig!("(I)V"), &[JValue::Int(0x00000080)]);
        clear_pending_jni_exception(env);
        let _ = env.call_method(&d_win, jni_str!("setLayout"), jni_sig!("(II)V"), &[JValue::Int(-1), JValue::Int(-1)]);
        clear_pending_jni_exception(env);
        let _ = env.call_method(&d_win, jni_str!("setFormat"), jni_sig!("(I)V"), &[JValue::Int(1)]);
        clear_pending_jni_exception(env);
        if let (Ok(jvm), Ok(g_win)) = (env.get_java_vm(), env.new_global_ref(&d_win)) {
            super::context::set_global_dialog_window(activity_ptr, jvm, g_win);
        }
        clear_pending_jni_exception(env);
    }

    if let (Ok(g_dlg), Ok(g_wv)) = (env.new_global_ref(&dialog), env.new_global_ref(webview)) {
        super::context::set_global_dialog_and_webview(activity_ptr, g_dlg, g_wv);
    }
    env.call_method(&dialog, jni_str!("show"), jni_sig!("()V"), &[])?;
    android_log("Dialog.show() executed successfully with in-app WebView");
    Ok(())
}

/// Mounts the in-app Android WebView inside the `NativeActivity` dialog.
///
/// # Safety
/// `activity` must be a valid non-null `ANativeActivity` pointer invoked on the Android UI thread.
#[cfg(target_os = "android")]
pub unsafe fn setup_inapp_webview(
    activity: *mut ndk_sys::ANativeActivity,
    url: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if activity.is_null() {
        return Err("ANativeActivity pointer is null".into());
    }
    unsafe {
        let env_ptr = (*activity).env;
        let mut unowned = EnvUnowned::from_raw(env_ptr as *mut _);

        let outcome = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
            android_log("Initializing in-app WebView via JNI...");
            let activity_obj = JObject::from_raw(env, (*activity).clazz as *mut _);

            let window = env.call_method(
                &activity_obj,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?.l()?;
            let _ = env.call_method(&window, jni_str!("addFlags"), jni_sig!("(I)V"), &[JValue::Int(0x00000080)]);
            clear_pending_jni_exception(env);
            let _ = env.call_method(&window, jni_str!("setFormat"), jni_sig!("(I)V"), &[JValue::Int(1)]);
            clear_pending_jni_exception(env);

            let webview_class = env.find_class(jni_str!("android/webkit/WebView"))?;
            let is_debug = cfg!(debug_assertions);
            let _ = env.call_static_method(
                &webview_class,
                jni_str!("setWebContentsDebuggingEnabled"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(is_debug)],
            );
            clear_pending_jni_exception(env);

            let webview = env.new_object(
                &webview_class,
                jni_sig!("(Landroid/content/Context;)V"),
                &[JValue::Object(&activity_obj)],
            )?;

            let _ = env.call_method(&webview, jni_str!("setKeepScreenOn"), jni_sig!("(Z)V"), &[JValue::Bool(true)]);
            clear_pending_jni_exception(env);
            env.call_method(&webview, jni_str!("setBackgroundColor"), jni_sig!("(I)V"), &[JValue::Int(0xFF0A0B0E_u32 as i32)])?;

            let client_class = env.find_class(jni_str!("android/webkit/WebViewClient"))?;
            let client = env.new_object(&client_class, jni_sig!("()V"), &[])?;
            env.call_method(&webview, jni_str!("setWebViewClient"), jni_sig!("(Landroid/webkit/WebViewClient;)V"), &[JValue::Object(&client)])?;

            if !install_webchrome_client(env, &activity_obj, &webview) {
                android_log("Falling back to default WebChromeClient");
                let chrome_client_class = env.find_class(jni_str!("android/webkit/WebChromeClient"))?;
                let chrome_client = env.new_object(&chrome_client_class, jni_sig!("()V"), &[])?;
                env.call_method(&webview, jni_str!("setWebChromeClient"), jni_sig!("(Landroid/webkit/WebChromeClient;)V"), &[JValue::Object(&chrome_client)])?;
            }

            configure_web_settings(env, &webview)?;
            mount_dialog(env, &activity_obj, &webview, activity as usize)?;

            let url_jstr = env.new_string(url)?;
            let url_obj: JObject = url_jstr.into();
            let base_url = url.split('?').next().unwrap_or(url);
            let base_url_jstr = env.new_string(base_url)?;
            let base_url_obj: JObject = base_url_jstr.into();
            let splash_html = build_splash_html(url);

            let splash_res = (|| -> Result<(), jni::errors::Error> {
                let splash_jstr = env.new_string(&splash_html)?;
                let splash_obj: JObject = splash_jstr.into();
                let mime_jstr = env.new_string("text/html")?;
                let mime_obj: JObject = mime_jstr.into();
                let enc_jstr = env.new_string("UTF-8")?;
                let enc_obj: JObject = enc_jstr.into();
                let null_obj = JObject::null();

                env.call_method(
                    &webview,
                    jni_str!("loadDataWithBaseURL"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &[
                        JValue::Object(&base_url_obj),
                        JValue::Object(&splash_obj),
                        JValue::Object(&mime_obj),
                        JValue::Object(&enc_obj),
                        JValue::Object(&null_obj),
                    ],
                )?;
                Ok(())
            })();

            if let Err(e) = splash_res {
                clear_pending_jni_exception(env);
                android_log(&format!("loadDataWithBaseURL failed ({:?}); falling back to direct loadUrl", e));
                env.call_method(
                    &webview,
                    jni_str!("loadUrl"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::Object(&url_obj)],
                )?;
            } else {
                android_log("Native WebView loaded animated startup progress splash screen via loadDataWithBaseURL");
            }

            clear_pending_jni_exception(env);
            android_log(&format!("Native WebView mounted and loaded URL: {}", base_url));
            Ok(())
        });

        // Guarantee no pending Java exception leaks back to ART when setup_inapp_webview returns.
        let _ = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
            clear_pending_jni_exception(env);
            Ok(())
        });

        match outcome.into_outcome() {
            jni::Outcome::Ok(()) => Ok(()),
            jni::Outcome::Err(e) => Err(Box::new(e)),
            jni::Outcome::Panic(_) => Err("JNI panic occurred during WebView setup".into()),
        }
    }
}

