#[cfg(target_os = "android")]
use std::os::raw::c_char;
#[cfg(target_os = "android")]
use std::sync::{Arc, OnceLock, RwLock};

#[cfg(target_os = "android")]
pub(crate) type JniGlobalEntry = Arc<(jni::JavaVM, jni::refs::Global<jni::objects::JObject<'static>>)>;

#[cfg(target_os = "android")]
static GLOBAL_CONTEXT: RwLock<Option<(usize, JniGlobalEntry)>> = RwLock::new(None);

#[cfg(target_os = "android")]
pub(crate) static GLOBAL_WAKELOCK: OnceLock<jni::refs::Global<jni::objects::JObject<'static>>> = OnceLock::new();

#[cfg(target_os = "android")]
static GLOBAL_DIALOG_WINDOW: RwLock<Option<(usize, JniGlobalEntry)>> = RwLock::new(None);

#[cfg(target_os = "android")]
type JniDialogWebviewEntry = (
    usize,
    jni::refs::Global<jni::objects::JObject<'static>>,
    jni::refs::Global<jni::objects::JObject<'static>>,
);

#[cfg(target_os = "android")]
static GLOBAL_DIALOG_WEBVIEW: RwLock<Option<JniDialogWebviewEntry>> = RwLock::new(None);

#[cfg(target_os = "android")]
static ANDROID_EPHEMERAL_LAUNCH_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(target_os = "android")]
pub(crate) fn issue_android_launch_token() -> String {
    let tok = hex::encode(rand::random::<[u8; 16]>());
    let mut guard = ANDROID_EPHEMERAL_LAUNCH_TOKEN.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(tok.clone());
    tok
}

#[cfg(target_os = "android")]
pub(crate) fn consume_android_launch_token(candidate: &str) -> bool {
    if candidate.is_empty() {
        return false;
    }
    let mut guard = ANDROID_EPHEMERAL_LAUNCH_TOKEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref expected) = *guard {
        let ok: bool = subtle::ConstantTimeEq::ct_eq(candidate.as_bytes(), expected.as_bytes()).into();
        if ok {
            *guard = None;
            return true;
        }
    }
    false
}

#[cfg(target_os = "android")]
pub(crate) fn set_global_context(
    activity_ptr: usize,
    jvm: jni::JavaVM,
    global_ref: jni::refs::Global<jni::objects::JObject<'static>>,
) {
    let mut guard = GLOBAL_CONTEXT.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some((activity_ptr, Arc::new((jvm, global_ref))));
}

#[cfg(target_os = "android")]
pub(crate) fn set_global_dialog_window(
    activity_ptr: usize,
    jvm: jni::JavaVM,
    global_win: jni::refs::Global<jni::objects::JObject<'static>>,
) {
    let mut guard = GLOBAL_DIALOG_WINDOW.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some((activity_ptr, Arc::new((jvm, global_win))));
}

#[cfg(target_os = "android")]
pub(crate) fn set_global_dialog_and_webview(
    activity_ptr: usize,
    dialog: jni::refs::Global<jni::objects::JObject<'static>>,
    webview: jni::refs::Global<jni::objects::JObject<'static>>,
) {
    let mut guard = GLOBAL_DIALOG_WEBVIEW.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some((activity_ptr, dialog, webview));
}

#[cfg(target_os = "android")]
fn cleanup_dialog_webview_entry(env: &mut jni::Env, entry: JniDialogWebviewEntry) {
    let (_, dialog, webview) = entry;
    let _ = env.call_method(&dialog, jni::jni_str!("dismiss"), jni::jni_sig!("()V"), &[]);
    if env.exception_check() {
        env.exception_clear();
    }
    // Detach WebView from its parent ViewGroup before destroying to prevent ART/WebView leaks & crashes.
    if let Ok(parent_val) = env.call_method(
        &webview,
        jni::jni_str!("getParent"),
        jni::jni_sig!("()Landroid/view/ViewParent;"),
        &[],
    ) {
        if let Ok(parent) = parent_val.l() {
            if !parent.is_null() {
                if let Ok(vg_cls) = env.find_class(jni::jni_str!("android/view/ViewGroup")) {
                    if env.is_instance_of(&parent, &vg_cls).unwrap_or(false) {
                        let _ = env.call_method(
                            &parent,
                            jni::jni_str!("removeView"),
                            jni::jni_sig!("(Landroid/view/View;)V"),
                            &[jni::objects::JValue::Object(webview.as_ref())],
                        );
                    }
                }
            }
        }
    }
    if env.exception_check() {
        env.exception_clear();
    }
    if let Ok(blank) = env.new_string("about:blank") {
        let blank_obj: jni::objects::JObject = blank.into();
        let _ = env.call_method(
            &webview,
            jni::jni_str!("loadUrl"),
            jni::jni_sig!("(Ljava/lang/String;)V"),
            &[jni::objects::JValue::Object(&blank_obj)],
        );
        if env.exception_check() {
            env.exception_clear();
        }
    }
    let _ = env.call_method(&webview, jni::jni_str!("destroy"), jni::jni_sig!("()V"), &[]);
    if env.exception_check() {
        env.exception_clear();
    }
}

#[cfg(target_os = "android")]
pub(crate) fn destroy_existing_dialog_and_webview(env: &mut jni::Env) {
    let entry = {
        let mut guard = GLOBAL_DIALOG_WEBVIEW.write().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    if let Some(entry) = entry {
        cleanup_dialog_webview_entry(env, entry);
    }
}

#[cfg(target_os = "android")]
pub(crate) fn destroy_dialog_and_webview_for(env: &mut jni::Env, activity_ptr: usize) {
    let entry = {
        let mut guard = GLOBAL_DIALOG_WEBVIEW.write().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(ptr, _, _)| *ptr == activity_ptr) {
            guard.take()
        } else {
            None
        }
    };
    if let Some(entry) = entry {
        cleanup_dialog_webview_entry(env, entry);
    }
}

#[cfg(target_os = "android")]
pub(crate) fn clear_global_android_refs_for(activity_ptr: usize) {
    let mut ctx_guard = GLOBAL_CONTEXT.write().unwrap_or_else(|e| e.into_inner());
    if ctx_guard
        .as_ref()
        .map(|(ptr, _)| *ptr == activity_ptr)
        .unwrap_or(false)
    {
        *ctx_guard = None;
    }
    drop(ctx_guard);

    let mut win_guard = GLOBAL_DIALOG_WINDOW.write().unwrap_or_else(|e| e.into_inner());
    if win_guard
        .as_ref()
        .map(|(ptr, _)| *ptr == activity_ptr)
        .unwrap_or(false)
    {
        *win_guard = None;
    }
}

#[cfg(target_os = "android")]
pub(crate) fn get_global_context() -> Option<JniGlobalEntry> {
    let guard = GLOBAL_CONTEXT.read().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|(_, entry)| Arc::clone(entry))
}

#[cfg(target_os = "android")]
pub(crate) fn get_global_dialog_window() -> Option<JniGlobalEntry> {
    let guard = GLOBAL_DIALOG_WINDOW.read().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|(_, entry)| Arc::clone(entry))
}

#[cfg(target_os = "android")]
pub fn android_log(msg: &str) {
    let tag = std::ffi::CString::new("TRUSWAP").unwrap_or_default();
    let c_msg = std::ffi::CString::new(msg).unwrap_or_default();
    unsafe {
        ndk_sys::__android_log_print(
            ndk_sys::android_LogPriority::ANDROID_LOG_INFO.0 as i32,
            tag.as_ptr(),
            c"%s".as_ptr() as *const c_char,
            c_msg.as_ptr(),
        );
    }
}

