#[cfg(target_os = "android")]
use super::context::{android_log, get_global_context};
#[cfg(target_os = "android")]
use super::webview::{clear_pending_jni_exception, load_tru_chrome_client_class};

#[cfg(target_os = "android")]
pub fn get_clipboard_text() -> Option<String> {
    let ctx_entry = get_global_context()?;
    let (jvm, activity_ref) = (&ctx_entry.0, &ctx_entry.1);
    jvm.attach_current_thread(|env: &mut jni::Env| -> Result<Option<String>, jni::errors::Error> {
        let activity_obj: &jni::objects::JObject = activity_ref.as_ref();
        // Dispatch via TruChromeClient on the Android Main Looper so API 26-27 (Android 8.0-8.1)
        // never throws RuntimeException("Can't create handler inside thread that has not called Looper.prepare()").
        let res = (|| -> Result<Option<String>, jni::errors::Error> {
            let cls_obj = load_tru_chrome_client_class(env, activity_obj)?;
            let jcls = env.as_cast::<jni::objects::JClass>(&cls_obj)?;
            let text_obj = env
                .call_static_method(
                    &*jcls,
                    jni::jni_str!("getClipboardText"),
                    jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[jni::objects::JValue::Object(activity_obj)],
                )?
                .l()?;
            if text_obj.is_null() {
                return Ok(None);
            }
            let cast_str = env.as_cast::<jni::objects::JString>(&text_obj)?;
            let raw_str = cast_str.try_to_string(env)?;
            let s = raw_str.trim().to_string();
            Ok(if s.is_empty() { None } else { Some(s) })
        })();
        if res.is_err() {
            clear_pending_jni_exception(env);
        }
        res
    })
    .unwrap_or(None)
}

#[cfg(target_os = "android")]
pub fn set_clipboard_text(text: &str) -> bool {
    let ctx_entry = match get_global_context() {
        Some(v) => v,
        None => return false,
    };
    let (jvm, activity_ref) = (&ctx_entry.0, &ctx_entry.1);
    jvm.attach_current_thread(|env: &mut jni::Env| -> Result<bool, jni::errors::Error> {
        let activity_obj: &jni::objects::JObject = activity_ref.as_ref();
        let res = (|| -> Result<bool, jni::errors::Error> {
            let cls_obj = load_tru_chrome_client_class(env, activity_obj)?;
            let jcls = env.as_cast::<jni::objects::JClass>(&cls_obj)?;
            let text_jstr = env.new_string(text)?;
            let text_obj: jni::objects::JObject = text_jstr.into();
            let ok = env
                .call_static_method(
                    &*jcls,
                    jni::jni_str!("setClipboardText"),
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)Z"),
                    &[
                        jni::objects::JValue::Object(activity_obj),
                        jni::objects::JValue::Object(&text_obj),
                    ],
                )?
                .z()?;
            Ok(ok)
        })();
        if res.is_err() {
            clear_pending_jni_exception(env);
        }
        res
    })
    .unwrap_or(false)
}

#[cfg(target_os = "android")]
pub fn open_browser_url(url: &str) -> bool {
    let Some(safe_url) = super::sanitize_external_browser_url(url) else {
        return false;
    };
    let ctx_entry = match get_global_context() {
        Some(v) => v,
        None => {
            android_log("GLOBAL_CONTEXT not initialized; unable to launch browser Intent");
            return false;
        }
    };
    let (jvm, activity_ref) = (&ctx_entry.0, &ctx_entry.1);
    jvm.attach_current_thread(|env: &mut jni::Env| -> Result<bool, jni::errors::Error> {
        let activity_obj: &jni::objects::JObject = activity_ref.as_ref();

        let action_str = env.new_string("android.intent.action.VIEW")?;
        let action_obj: jni::objects::JObject = action_str.into();

        let uri_class = env.find_class(jni::jni_str!("android/net/Uri"))?;
        let url_str = env.new_string(&safe_url)?;
        let url_obj: jni::objects::JObject = url_str.into();

        let uri_val = env.call_static_method(
            &uri_class,
            jni::jni_str!("parse"),
            jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
            &[jni::objects::JValue::Object(&url_obj)],
        )?;
        let uri = uri_val.l()?;
        if uri.is_null() {
            return Ok(false);
        }

        let intent_class = env.find_class(jni::jni_str!("android/content/Intent"))?;
        let intent = env.new_object(
            &intent_class,
            jni::jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[
                jni::objects::JValue::Object(&action_obj),
                jni::objects::JValue::Object(&uri),
            ],
        )?;

        // Intent.FLAG_ACTIVITY_NEW_TASK = 0x10000000
        let _ = env.call_method(
            &intent,
            jni::jni_str!("addFlags"),
            jni::jni_sig!("(I)Landroid/content/Intent;"),
            &[jni::objects::JValue::Int(0x10000000)],
        )?;

        let res = env.call_method(
            activity_obj,
            jni::jni_str!("startActivity"),
            jni::jni_sig!("(Landroid/content/Intent;)V"),
            &[jni::objects::JValue::Object(&intent)],
        );

        if env.exception_check() {
            env.exception_clear();
        }

        match res {
            Ok(_) => {
                android_log(&format!("External URL dispatched to system browser: {}", safe_url));
                Ok(true)
            }
            Err(e) => {
                android_log(&format!("Failed to startActivity for URL: {:?}", e));
                Ok(false)
            }
        }
    }).unwrap_or(false)
}

