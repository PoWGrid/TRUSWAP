#[cfg(target_os = "android")]
use super::context::{android_log, get_global_context, GLOBAL_WAKELOCK};
#[cfg(target_os = "android")]
use super::webview::{clear_pending_jni_exception, load_tru_chrome_client_class};

#[cfg(target_os = "android")]
static BATTERY_OPT_PROMPTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "android")]
pub fn acquire_native_wake_lock(env: &mut jni::Env, activity_obj: &jni::objects::JObject) {
    if GLOBAL_WAKELOCK.get().is_some() {
        return;
    }
    let res = (|| -> Result<(), jni::errors::Error> {
        let pm_service_name = env.new_string("power")?;
        let pm_service_obj: jni::objects::JObject = pm_service_name.into();
        let pm_val = env.call_method(
            activity_obj,
            jni::jni_str!("getSystemService"),
            jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[jni::objects::JValue::Object(&pm_service_obj)],
        )?;
        let pm = pm_val.l()?;
        if pm.is_null() {
            android_log("PowerManager service unavailable for WakeLock");
            return Ok(());
        }

        // PowerManager.PARTIAL_WAKE_LOCK = 1 (0x00000001)
        let tag = env.new_string("TRUSWAP::EngineWakeLock")?;
        let tag_obj: jni::objects::JObject = tag.into();
        let wl_val = env.call_method(
            &pm,
            jni::jni_str!("newWakeLock"),
            jni::jni_sig!("(ILjava/lang/String;)Landroid/os/PowerManager$WakeLock;"),
            &[jni::objects::JValue::Int(1), jni::objects::JValue::Object(&tag_obj)],
        )?;
        let wl = wl_val.l()?;
        if wl.is_null() {
            android_log("Failed to create PowerManager.WakeLock");
            return Ok(());
        }

        let _ = env.call_method(
            &wl,
            jni::jni_str!("setReferenceCounted"),
            jni::jni_sig!("(Z)V"),
            &[jni::objects::JValue::Bool(false)],
        );
        clear_pending_jni_exception(env);

        let _ = env.call_method(
            &wl,
            jni::jni_str!("acquire"),
            jni::jni_sig!("()V"),
            &[],
        );
        clear_pending_jni_exception(env);

        if let Ok(global_wl) = env.new_global_ref(&wl) {
            let _ = GLOBAL_WAKELOCK.set(global_wl);
            android_log("Native PowerManager PARTIAL_WAKE_LOCK acquired - CPU Doze Mode suspension prevented");
        }
        clear_pending_jni_exception(env);
        Ok(())
    })();

    if let Err(e) = res {
        clear_pending_jni_exception(env);
        android_log(&format!("Failed to acquire native WakeLock: {:?}", e));
    }
}

#[cfg(target_os = "android")]
pub fn request_battery_optimization_exemption(env: &mut jni::Env, activity_obj: &jni::objects::JObject) {
    if BATTERY_OPT_PROMPTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let res = (|| -> Result<(), jni::errors::Error> {
        let pm_service_name = env.new_string("power")?;
        let pm_service_obj: jni::objects::JObject = pm_service_name.into();
        let pm_val = env.call_method(
            activity_obj,
            jni::jni_str!("getSystemService"),
            jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[jni::objects::JValue::Object(&pm_service_obj)],
        )?;
        let pm = pm_val.l()?;
        if pm.is_null() {
            return Ok(());
        }

        let pkg_val = env.call_method(
            activity_obj,
            jni::jni_str!("getPackageName"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?;
        let pkg_obj = pkg_val.l()?;
        if pkg_obj.is_null() {
            return Ok(());
        }

        let is_ignoring = env.call_method(
            &pm,
            jni::jni_str!("isIgnoringBatteryOptimizations"),
            jni::jni_sig!("(Ljava/lang/String;)Z"),
            &[jni::objects::JValue::Object(&pkg_obj)],
        )?.z().unwrap_or(false);

        if is_ignoring {
            android_log("App is already whitelisted for Battery Optimization exemption");
            return Ok(());
        }

        android_log("Requesting Battery Optimization exemption to ensure 24/7 background swap safety...");
        let pkg_cast = env.as_cast::<jni::objects::JString>(&pkg_obj)?;
        let pkg_name = pkg_cast.try_to_string(env)?;

        let action_str = env.new_string("android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS")?;
        let action_obj: jni::objects::JObject = action_str.into();
        let intent_class = env.find_class(jni::jni_str!("android/content/Intent"))?;
        let intent = env.new_object(
            &intent_class,
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[jni::objects::JValue::Object(&action_obj)],
        )?;

        let uri_class = env.find_class(jni::jni_str!("android/net/Uri"))?;
        let uri_str = env.new_string(format!("package:{}", pkg_name))?;
        let uri_str_obj: jni::objects::JObject = uri_str.into();
        let uri_val = env.call_static_method(
            &uri_class,
            jni::jni_str!("parse"),
            jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
            &[jni::objects::JValue::Object(&uri_str_obj)],
        )?;
        let uri_obj = uri_val.l()?;

        let _ = env.call_method(
            &intent,
            jni::jni_str!("setData"),
            jni::jni_sig!("(Landroid/net/Uri;)Landroid/content/Intent;"),
            &[jni::objects::JValue::Object(&uri_obj)],
        );
        clear_pending_jni_exception(env);

        let start_res = env.call_method(
            activity_obj,
            jni::jni_str!("startActivity"),
            jni::jni_sig!("(Landroid/content/Intent;)V"),
            &[jni::objects::JValue::Object(&intent)],
        );
        clear_pending_jni_exception(env);
        if start_res.is_ok() {
            android_log("Battery optimization intent dispatched successfully");
        }
        Ok(())
    })();

    if let Err(e) = res {
        clear_pending_jni_exception(env);
        android_log(&format!("Battery optimization prompt notice (ignorable): {:?}", e));
    }
}

#[cfg(target_os = "android")]
pub fn ensure_camera_permission() -> bool {
    let Some(ctx_entry) = get_global_context() else {
        return false;
    };
    let (jvm, activity_ref) = (&ctx_entry.0, &ctx_entry.1);
    let res: Result<bool, jni::errors::Error> = jvm.attach_current_thread(|env: &mut jni::Env| {
        let activity_obj: &jni::objects::JObject = activity_ref.as_ref();
        let camera_perm = env.new_string("android.permission.CAMERA")?;
        let camera_perm_obj: jni::objects::JObject = camera_perm.into();
        let check_res = env.call_method(
            activity_obj,
            jni::jni_str!("checkSelfPermission"),
            jni::jni_sig!("(Ljava/lang/String;)I"),
            &[jni::objects::JValue::Object(&camera_perm_obj)],
        )?;
        if check_res.i()? != 0 {
            android_log("Requesting android.permission.CAMERA on UI thread via TruChromeClient...");
            let mut dispatched = false;
            if let Ok(cls_obj) = load_tru_chrome_client_class(env, activity_obj) {
                if let Ok(jcls) = env.as_cast::<jni::objects::JClass>(&cls_obj) {
                    if env
                        .call_static_method(
                            &*jcls,
                            jni::jni_str!("requestCameraPermission"),
                            jni::jni_sig!("(Landroid/app/Activity;)V"),
                            &[jni::objects::JValue::Object(activity_obj)],
                        )
                        .is_ok()
                    {
                        dispatched = true;
                    }
                }
            }
            clear_pending_jni_exception(env);
            if !dispatched {
                android_log("TruChromeClient UI-thread camera permission dispatch unavailable; skipping worker-thread requestPermissions");
            }
            Ok(false)
        } else {
            Ok(true)
        }
    });
    res.unwrap_or(false)
}

