#[cfg(target_os = "android")]
use jni::objects::{JByteArray, JObject, JValue};
#[cfg(target_os = "android")]
use jni::{jni_sig, jni_str};
#[cfg(target_os = "android")]
use super::context::{android_log, get_global_context};

#[cfg(target_os = "android")]
fn run_keystore_cipher(method_name: &str, input: &[u8], zeroize_input: bool) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    let ctx_entry = get_global_context()
        .ok_or_else(|| "Global Android context not initialized".to_string())?;
    let (jvm, activity_ref) = (&ctx_entry.0, &ctx_entry.1);

    jvm.attach_current_thread(|env: &mut jni::Env| -> Result<zeroize::Zeroizing<Vec<u8>>, jni::errors::Error> {
        let activity_obj: &JObject = activity_ref.as_ref();
        let cls_obj = super::webview::load_tru_chrome_client_class(env, activity_obj)?;
        let jcls = env.as_cast::<jni::objects::JClass>(&cls_obj)?;
        let in_jbytes = env.byte_array_from_slice(input)?;
        let res_val = if method_name == "sealKeyWithAndroidKeyStore" {
            env.call_static_method(
                &*jcls,
                jni_str!("sealKeyWithAndroidKeyStore"),
                jni_sig!("([B)[B"),
                &[JValue::Object(&in_jbytes)],
            )
        } else {
            env.call_static_method(
                &*jcls,
                jni_str!("unsealKeyWithAndroidKeyStore"),
                jni_sig!("([B)[B"),
                &[JValue::Object(&in_jbytes)],
            )
        };
        if res_val.is_err() {
            // Clear any pending Java exception before calling JNI array methods (prevents ART CheckJNI abort).
            env.exception_clear();
        }
        if zeroize_input && !input.is_empty() {
            let zeros = vec![0i8; input.len()];
            let _ = in_jbytes.set_region(env, 0, &zeros);
        }
        let res_obj = res_val?.l()?;
        if res_obj.is_null() {
            android_log(&format!("[KEYSTORE] {} returned null", method_name));
            return Err(jni::errors::Error::JavaException);
        }

        let jbarr = unsafe { JByteArray::from_raw(env, res_obj.into_raw() as jni::sys::jbyteArray) };
        let bytes = zeroize::Zeroizing::new(env.convert_byte_array(&jbarr)?);
        let zeros = vec![0i8; bytes.len()];
        let _ = jbarr.set_region(env, 0, &zeros);
        Ok(bytes)
    })
    .map_err(|e| format!("AndroidKeyStore {} failed: {:?}", method_name, e))
}

#[cfg(target_os = "android")]
pub fn seal_key(key: &[u8; 32]) -> Result<Vec<u8>, String> {
    let bytes = run_keystore_cipher("sealKeyWithAndroidKeyStore", key, true)?;
    android_log(&format!(
        "[KEYSTORE] Master key successfully sealed with AndroidKeyStore ({} bytes)",
        bytes.len()
    ));
    Ok(bytes.to_vec())
}

#[cfg(target_os = "android")]
pub fn unseal_key(sealed_data: &[u8]) -> Result<[u8; 32], String> {
    let bytes = run_keystore_cipher("unsealKeyWithAndroidKeyStore", sealed_data, false)?;
    android_log(&format!(
        "[KEYSTORE] Master key successfully unsealed with AndroidKeyStore ({} bytes)",
        bytes.len()
    ));

    if bytes.len() != 32 {
        return Err(format!(
            "Unsealed key length mismatch: expected 32, got {}",
            bytes.len()
        ));
    }

    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}
