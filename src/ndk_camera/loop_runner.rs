#[cfg(target_os = "android")]
use std::ffi::{c_int, c_void};
#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "android")]
use std::sync::Arc;
#[cfg(target_os = "android")]
use std::time::{Duration, Instant};

#[cfg(target_os = "android")]
use super::device::{
    log_android, on_device_disconnected, on_device_error, select_camera, CameraDeviceContext,
    ScopedAImage,
};
#[cfg(target_os = "android")]
use super::frames::{convert_yuv_to_preview_rgb, encode_preview_jpeg, rotate_y_plane_to_portrait};
#[cfg(target_os = "android")]
use super::qr_worker::spawn_qr_worker;
#[cfg(target_os = "android")]
use super::session::{create_camera_session, create_preview_request};
#[cfg(target_os = "android")]
use super::types::CameraFacing;

#[cfg(target_os = "android")]
struct CameraDeviceResources {
    manager: *mut ndk_sys::ACameraManager,
    device: *mut ndk_sys::ACameraDevice,
    cb_ctx: *mut CameraDeviceContext,
}

#[cfg(target_os = "android")]
impl Drop for CameraDeviceResources {
    fn drop(&mut self) {
        unsafe {
            // Close device before freeing callback context so NDK callbacks cannot observe freed memory.
            if !self.device.is_null() {
                ndk_sys::ACameraDevice_close(self.device);
            }
            if !self.manager.is_null() {
                ndk_sys::ACameraManager_delete(self.manager);
            }
            if !self.cb_ctx.is_null() {
                drop(Box::from_raw(self.cb_ctx));
            }
        }
    }
}

#[cfg(target_os = "android")]
struct CameraSessionResources {
    reader: *mut ndk_sys::AImageReader,
    session_output: *mut ndk_sys::ACaptureSessionOutput,
    container: *mut ndk_sys::ACaptureSessionOutputContainer,
    session: *mut ndk_sys::ACameraCaptureSession,
    output_target: *mut ndk_sys::ACameraOutputTarget,
    request: *mut ndk_sys::ACaptureRequest,
}

#[cfg(target_os = "android")]
impl Drop for CameraSessionResources {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                ndk_sys::ACameraCaptureSession_stopRepeating(self.session);
                ndk_sys::ACameraCaptureSession_close(self.session);
            }
            if !self.request.is_null() {
                ndk_sys::ACaptureRequest_free(self.request);
            }
            if !self.output_target.is_null() {
                ndk_sys::ACameraOutputTarget_free(self.output_target);
            }
            if !self.container.is_null() {
                ndk_sys::ACaptureSessionOutputContainer_free(self.container);
            }
            if !self.session_output.is_null() {
                ndk_sys::ACaptureSessionOutput_free(self.session_output);
            }
            if !self.reader.is_null() {
                ndk_sys::AImageReader_delete(self.reader);
            }
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) fn run_camera_loop<FCode, FFrame, FErr>(
    facing: CameraFacing,
    stop_signal: Arc<AtomicBool>,
    on_code: FCode,
    on_frame: FFrame,
    on_error: FErr,
) where
    FCode: Fn(String) + Send + Sync + 'static,
    FFrame: Fn(String) + Send + Sync + 'static,
    FErr: Fn(String) + Send + Sync + 'static,
{
    log_android(&format!("Initializing camera manager for QR scanner (facing: {:?})...", facing));
    let manager = unsafe { ndk_sys::ACameraManager_create() };
    if manager.is_null() {
        log_android("ERROR: ACameraManager_create returned NULL");
        on_error("Camera service unavailable on this device.".into());
        return;
    }

    let (camera_id, is_front, _sensor_orient, supported_sizes, fps_range) = unsafe { select_camera(manager, facing) };
    log_android(&format!(
        "Opened camera ID: {:?} (is_front: {}, supported YUV sizes: {:?}, target FPS range: {:?})",
        camera_id, is_front, supported_sizes, fps_range
    ));

    let hardware_failed = Arc::new(AtomicBool::new(false));
    let cb_ctx = Box::into_raw(Box::new(CameraDeviceContext {
        stop_signal: stop_signal.clone(),
        hardware_failed: hardware_failed.clone(),
    }));
    let mut device_res = CameraDeviceResources {
        manager,
        device: std::ptr::null_mut(),
        cb_ctx,
    };

    let mut device_callbacks = ndk_sys::ACameraDevice_StateCallbacks {
        context: cb_ctx as *mut c_void,
        onDisconnected: Some(on_device_disconnected),
        onError: Some(on_device_error),
    };

    let mut device: *mut ndk_sys::ACameraDevice = std::ptr::null_mut();
    let mut attempts = 0;
    let mut status = unsafe {
        ndk_sys::ACameraManager_openCamera(
            manager,
            camera_id.as_ptr(),
            &mut device_callbacks,
            &mut device,
        )
    };

    while attempts < 25 && (status.0 != 0 || device.is_null()) && !stop_signal.load(Ordering::SeqCst) {
        attempts += 1;
        std::thread::sleep(Duration::from_millis(250));
        if stop_signal.load(Ordering::SeqCst) {
            break;
        }
        status = unsafe {
            ndk_sys::ACameraManager_openCamera(
                manager,
                camera_id.as_ptr(),
                &mut device_callbacks,
                &mut device,
            )
        };
    }

    if status.0 != 0 || device.is_null() {
        log_android(&format!("ERROR: Failed to open camera device: status {}", status.0));
        if !stop_signal.load(Ordering::SeqCst) || hardware_failed.load(Ordering::SeqCst) {
            on_error("Unable to open camera — permission denied or camera busy.".into());
        }
        return;
    }
    device_res.device = device;

    let mut candidate_sizes: Vec<(i32, i32)> = supported_sizes.clone();
    candidate_sizes.sort_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)));

    let target_res = candidate_sizes
        .iter()
        .copied()
        .find(|&(w, h)| (w == 1920 && h == 1080) || (w == 1080 && h == 1920))
        .or_else(|| candidate_sizes.iter().copied().find(|&(w, h)| (w == 1280 && h == 720) || (w == 720 && h == 1280)))
        .or_else(|| candidate_sizes.iter().copied().find(|&(w, h)| (w * h) >= (1280 * 720) && (w * h) <= (1920 * 1080)))
        .or_else(|| candidate_sizes.iter().copied().find(|&(w, h)| w > 0 && h > 0 && (w * h) <= (1920 * 1080)))
        .or_else(|| candidate_sizes.last().copied())
        .unwrap_or((1280, 720));

    let mut actual_w = target_res.0;
    let mut actual_h = target_res.1;

    let mut reader: *mut ndk_sys::AImageReader = std::ptr::null_mut();
    let s = unsafe {
        ndk_sys::AImageReader_new(
            actual_w,
            actual_h,
            ndk_sys::AIMAGE_FORMATS::AIMAGE_FORMAT_YUV_420_888.0 as i32,
            3,
            &mut reader,
        )
    };

    if s.0 != 0 || reader.is_null() {
        reader = std::ptr::null_mut();
        actual_w = 1280;
        actual_h = 720;
        let s2 = unsafe {
            ndk_sys::AImageReader_new(
                actual_w,
                actual_h,
                ndk_sys::AIMAGE_FORMATS::AIMAGE_FORMAT_YUV_420_888.0 as i32,
                3,
                &mut reader,
            )
        };
        if s2.0 != 0 || reader.is_null() {
            log_android(&format!("ERROR: Failed to create fallback AImageReader: status {}", s2.0));
            on_error("Failed to initialize camera image buffer.".into());
            return;
        }
    }

    let mut session_res = CameraSessionResources {
        reader,
        session_output: std::ptr::null_mut(),
        container: std::ptr::null_mut(),
        session: std::ptr::null_mut(),
        output_target: std::ptr::null_mut(),
        request: std::ptr::null_mut(),
    };

    log_android(&format!("✓ AImageReader initialized with high-res {}x{}", actual_w, actual_h));

    let mut window: *mut ndk_sys::ANativeWindow = std::ptr::null_mut();
    let status = unsafe { ndk_sys::AImageReader_getWindow(reader, &mut window) };
    if status.0 != 0 || window.is_null() {
        log_android(&format!("ERROR: Failed to get ANativeWindow: status {}", status.0));
        on_error("Failed to bind camera preview surface.".into());
        return;
    }

    let (container, session_output, session) = match unsafe { create_camera_session(device, window) } {
        Ok(t) => t,
        Err(e) => {
            log_android(&format!("ERROR: {}", e));
            on_error(format!("Camera capture session failed: {}", e));
            return;
        }
    };
    session_res.container = container;
    session_res.session_output = session_output;
    session_res.session = session;

    let (output_target, request) = match unsafe { create_preview_request(device, window, session, fps_range) } {
        Ok(t) => t,
        Err(e) => {
            log_android(&format!("ERROR: {}", e));
            on_error(format!("Camera preview failed: {}", e));
            return;
        }
    };
    session_res.output_target = output_target;
    session_res.request = request;

    log_android("✓ Camera preview active! Spawning multi-resolution QR worker...");

    let w = actual_w as usize;
    let h = actual_h as usize;
    let pw = h;
    let ph = w;

    let (scan_tx, scan_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    let worker_busy = Arc::new(AtomicBool::new(false));
    let stop_signal_scan = stop_signal.clone();
    let on_code_arc = Arc::new(on_code);

    spawn_qr_worker(
        scan_rx,
        pw,
        ph,
        stop_signal_scan,
        worker_busy.clone(),
        on_code_arc,
    );

    let mut rot_luma = vec![0u8; pw * ph];
    let preview_w = pw / 2;
    let preview_h = ph / 2;
    let mut preview_rgb = vec![0u8; preview_w * preview_h * 3];
    let mut last_frame_time = Instant::now() - Duration::from_secs(1);

    while !stop_signal.load(Ordering::Relaxed) {
        let mut raw_image: *mut ndk_sys::AImage = std::ptr::null_mut();
        let acquire_status = unsafe { ndk_sys::AImageReader_acquireLatestImage(reader, &mut raw_image) };

        if acquire_status.0 == 0 && !raw_image.is_null() {
            let _scoped = ScopedAImage(raw_image);

            let mut y_ptr: *mut u8 = std::ptr::null_mut();
            let mut y_len: c_int = 0;
            let mut y_stride: i32 = 0;
            let mut u_ptr: *mut u8 = std::ptr::null_mut();
            let mut u_len: c_int = 0;
            let mut u_stride: i32 = 0;
            let mut u_pix_stride: i32 = 1;
            let mut v_ptr: *mut u8 = std::ptr::null_mut();
            let mut v_len: c_int = 0;
            let mut v_stride: i32 = 0;
            let mut v_pix_stride: i32 = 1;

            let (y_ok, u_ok, v_ok) = unsafe {
                let s_yd = ndk_sys::AImage_getPlaneData(raw_image, 0, &mut y_ptr, &mut y_len);
                let s_ys = ndk_sys::AImage_getPlaneRowStride(raw_image, 0, &mut y_stride);
                let s_ud = ndk_sys::AImage_getPlaneData(raw_image, 1, &mut u_ptr, &mut u_len);
                let s_us = ndk_sys::AImage_getPlaneRowStride(raw_image, 1, &mut u_stride);
                let s_up = ndk_sys::AImage_getPlanePixelStride(raw_image, 1, &mut u_pix_stride);
                let s_vd = ndk_sys::AImage_getPlaneData(raw_image, 2, &mut v_ptr, &mut v_len);
                let s_vs = ndk_sys::AImage_getPlaneRowStride(raw_image, 2, &mut v_stride);
                let s_vp = ndk_sys::AImage_getPlanePixelStride(raw_image, 2, &mut v_pix_stride);
                (
                    s_yd.0 == 0 && s_ys.0 == 0 && !y_ptr.is_null() && y_len > 0 && y_stride > 0,
                    s_ud.0 == 0 && s_us.0 == 0 && s_up.0 == 0 && !u_ptr.is_null() && u_len > 0 && u_stride > 0 && u_pix_stride > 0,
                    s_vd.0 == 0 && s_vs.0 == 0 && s_vp.0 == 0 && !v_ptr.is_null() && v_len > 0 && v_stride > 0 && v_pix_stride > 0,
                )
            };

            if y_ok {
                let y_slice = unsafe { std::slice::from_raw_parts(y_ptr, y_len as usize) };
                let has_chroma = u_ok && v_ok;
                let u_slice = if has_chroma { unsafe { std::slice::from_raw_parts(u_ptr, u_len as usize) } } else { &[] };
                let v_slice = if has_chroma { unsafe { std::slice::from_raw_parts(v_ptr, v_len as usize) } } else { &[] };

                let s_y = y_stride as usize;
                let s_u = if has_chroma { u_stride as usize } else { 0 };
                let s_v = if has_chroma { v_stride as usize } else { 0 };
                let p_u = if has_chroma { u_pix_stride as usize } else { 1 };
                let p_v = if has_chroma { v_pix_stride as usize } else { 1 };

                if !worker_busy.load(Ordering::Acquire) {
                    rotate_y_plane_to_portrait(y_slice, &mut rot_luma, w, pw, ph, s_y, is_front);
                    if worker_busy
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                        && scan_tx.try_send(rot_luma.clone()).is_err()
                    {
                        worker_busy.store(false, Ordering::Release);
                    }
                }

                if last_frame_time.elapsed() >= Duration::from_millis(15) {
                    convert_yuv_to_preview_rgb(
                        y_slice, u_slice, v_slice, &mut preview_rgb, has_chroma,
                        w, pw, preview_w, preview_h, s_y, s_u, s_v, p_u, p_v, is_front,
                    );

                    if let Some(b64) = encode_preview_jpeg(&preview_rgb, preview_w, preview_h) {
                        on_frame(b64);
                        last_frame_time = Instant::now();
                    }
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    if hardware_failed.load(Ordering::SeqCst) {
        on_error("Camera disconnected or encountered a hardware error.".into());
    }
    log_android("Cleaning up and closing camera session...");
    drop(session_res);
    drop(device_res);
    log_android("Camera closed cleanly.");
}
