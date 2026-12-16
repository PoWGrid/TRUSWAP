#[cfg(target_os = "android")]
use std::ffi::{c_int, c_void, CStr, CString};
#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "android")]
use std::sync::Arc;
#[cfg(target_os = "android")]
use super::types::CameraFacing;

#[cfg(target_os = "android")]
pub(crate) struct CameraDeviceContext {
    pub(crate) stop_signal: Arc<AtomicBool>,
    pub(crate) hardware_failed: Arc<AtomicBool>,
}

#[cfg(target_os = "android")]
pub(crate) fn log_android(msg: &str) {
    crate::android::android_log(&format!("[NDK-CAM] {}", msg));
}

#[cfg(target_os = "android")]
pub(crate) struct ScopedAImage(pub *mut ndk_sys::AImage);

#[cfg(target_os = "android")]
impl Drop for ScopedAImage {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { ndk_sys::AImage_delete(self.0) };
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) unsafe extern "C" fn on_device_disconnected(context: *mut c_void, _device: *mut ndk_sys::ACameraDevice) {
    log_android("Camera device disconnected");
    if !context.is_null() {
        let ctx = &*(context as *const CameraDeviceContext);
        ctx.hardware_failed.store(true, Ordering::SeqCst);
        ctx.stop_signal.store(true, Ordering::SeqCst);
    }
}

#[cfg(target_os = "android")]
pub(crate) unsafe extern "C" fn on_device_error(context: *mut c_void, _device: *mut ndk_sys::ACameraDevice, error: c_int) {
    log_android(&format!("Camera device error code: {}", error));
    if !context.is_null() {
        let ctx = &*(context as *const CameraDeviceContext);
        ctx.hardware_failed.store(true, Ordering::SeqCst);
        ctx.stop_signal.store(true, Ordering::SeqCst);
    }
}

#[cfg(target_os = "android")]
pub(crate) type SelectedCameraInfo = (CString, bool, i32, Vec<(i32, i32)>, (i32, i32));

#[cfg(target_os = "android")]
pub(crate) unsafe fn select_camera(
    manager: *mut ndk_sys::ACameraManager,
    facing: CameraFacing,
) -> SelectedCameraInfo {
    let target_facing = match facing {
        CameraFacing::Back => ndk_sys::acamera_metadata_enum_acamera_lens_facing::ACAMERA_LENS_FACING_BACK.0 as u8,
        CameraFacing::Front => ndk_sys::acamera_metadata_enum_acamera_lens_facing::ACAMERA_LENS_FACING_FRONT.0 as u8,
    };
    let mut id_list: *mut ndk_sys::ACameraIdList = std::ptr::null_mut();
    if ndk_sys::ACameraManager_getCameraIdList(manager, &mut id_list).0 == 0 && !id_list.is_null() {
        let num = (*id_list).numCameras;
        let camera_ids = (*id_list).cameraIds;
        if !camera_ids.is_null() && num > 0 {
        for i in 0..num {
            let id_ptr = *camera_ids.add(i as usize);
            if id_ptr.is_null() {
                continue;
            }
            let mut chars: *mut ndk_sys::ACameraMetadata = std::ptr::null_mut();
            if ndk_sys::ACameraManager_getCameraCharacteristics(manager, id_ptr, &mut chars).0 == 0
                && !chars.is_null()
            {
                let mut entry = std::mem::MaybeUninit::uninit();
                let mut match_found = false;
                let mut orientation = 90;

                if ndk_sys::ACameraMetadata_getConstEntry(
                    chars,
                    ndk_sys::acamera_metadata_tag::ACAMERA_LENS_FACING.0,
                    entry.as_mut_ptr(),
                ).0 == 0 {
                    let entry = entry.assume_init();
                    if entry.count > 0 && !entry.data.u8_.is_null() {
                        let actual_facing = *entry.data.u8_;
                        if actual_facing == target_facing {
                            match_found = true;
                        }
                    }
                }

                if match_found {
                    let mut orient_entry = std::mem::MaybeUninit::uninit();
                    if ndk_sys::ACameraMetadata_getConstEntry(
                        chars,
                        ndk_sys::acamera_metadata_tag::ACAMERA_SENSOR_ORIENTATION.0,
                        orient_entry.as_mut_ptr(),
                    ).0 == 0 {
                        let orient_entry = orient_entry.assume_init();
                        if orient_entry.count > 0 && !orient_entry.data.i32_.is_null() {
                            orientation = *orient_entry.data.i32_;
                        }
                    }

                    let mut supported_yuv_sizes = Vec::new();
                    let mut stream_entry = std::mem::MaybeUninit::uninit();
                    if ndk_sys::ACameraMetadata_getConstEntry(
                        chars,
                        ndk_sys::acamera_metadata_tag::ACAMERA_SCALER_AVAILABLE_STREAM_CONFIGURATIONS.0,
                        stream_entry.as_mut_ptr(),
                    ).0 == 0 {
                        let stream_entry = stream_entry.assume_init();
                        if stream_entry.count > 0 && !stream_entry.data.i32_.is_null() {
                            let count = stream_entry.count as usize;
                            let data = std::slice::from_raw_parts(stream_entry.data.i32_, count);
                            for chunk in data.as_chunks::<4>().0 {
                                let format = chunk[0];
                                let width = chunk[1];
                                let height = chunk[2];
                                let is_input = chunk[3];
                                // 0x23 = 35 = AIMAGE_FORMAT_YUV_420_888
                                if format == 35 && is_input == 0 {
                                    supported_yuv_sizes.push((width, height));
                                }
                            }
                        }
                    }

                    let mut best_fps_range = (30, 30);
                    let mut fps_entry = std::mem::MaybeUninit::uninit();
                    if ndk_sys::ACameraMetadata_getConstEntry(
                        chars,
                        ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES.0,
                        fps_entry.as_mut_ptr(),
                    ).0 == 0 {
                        let fps_entry = fps_entry.assume_init();
                        if fps_entry.count > 0 && !fps_entry.data.i32_.is_null() {
                            let count = fps_entry.count as usize;
                            let data = std::slice::from_raw_parts(fps_entry.data.i32_, count);
                            for chunk in data.as_chunks::<2>().0 {
                                let min_fps = chunk[0];
                                let max_fps = chunk[1];
                                if max_fps >= best_fps_range.1 && min_fps >= 15 {
                                    best_fps_range = (min_fps, max_fps);
                                }
                            }
                        }
                    }

                    let cstr = CStr::from_ptr(id_ptr).to_owned();
                    ndk_sys::ACameraMetadata_free(chars);
                    ndk_sys::ACameraManager_deleteCameraIdList(id_list);
                    return (cstr, facing == CameraFacing::Front, orientation, supported_yuv_sizes, best_fps_range);
                }
                ndk_sys::ACameraMetadata_free(chars);
            }
        }
        }
        ndk_sys::ACameraManager_deleteCameraIdList(id_list);
    }
    let is_front = facing == CameraFacing::Front;
    let fallback_id = CString::new(if is_front { "1" } else { "0" }).unwrap_or_default();
    (fallback_id, is_front, if is_front { 270 } else { 90 }, vec![(1920, 1080), (1280, 720), (640, 480)], (30, 30))
}

