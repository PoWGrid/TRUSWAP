#[cfg(target_os = "android")]
use super::device::log_android;

#[cfg(target_os = "android")]
pub(crate) unsafe fn create_camera_session(
    device: *mut ndk_sys::ACameraDevice,
    window: *mut ndk_sys::ANativeWindow,
) -> Result<
    (
        *mut ndk_sys::ACaptureSessionOutputContainer,
        *mut ndk_sys::ACaptureSessionOutput,
        *mut ndk_sys::ACameraCaptureSession,
    ),
    String,
> {
    let mut session_output: *mut ndk_sys::ACaptureSessionOutput = std::ptr::null_mut();
    let out_status = ndk_sys::ACaptureSessionOutput_create(
        window as *mut ndk_sys::ACameraWindowType,
        &mut session_output,
    );
    if out_status.0 != 0 || session_output.is_null() {
        return Err(format!(
            "Failed to create capture session output: status {}",
            out_status.0
        ));
    }

    let mut container: *mut ndk_sys::ACaptureSessionOutputContainer = std::ptr::null_mut();
    let cont_status = ndk_sys::ACaptureSessionOutputContainer_create(&mut container);
    if cont_status.0 != 0 || container.is_null() {
        ndk_sys::ACaptureSessionOutput_free(session_output);
        return Err(format!(
            "Failed to create capture session output container: status {}",
            cont_status.0
        ));
    }
    let add_status = ndk_sys::ACaptureSessionOutputContainer_add(container, session_output);
    if add_status.0 != 0 {
        ndk_sys::ACaptureSessionOutputContainer_free(container);
        ndk_sys::ACaptureSessionOutput_free(session_output);
        return Err(format!(
            "Failed to add output to capture session container: status {}",
            add_status.0
        ));
    }

    let session_callbacks = ndk_sys::ACameraCaptureSession_stateCallbacks {
        context: std::ptr::null_mut(),
        onClosed: None,
        onReady: None,
        onActive: None,
    };

    let mut session: *mut ndk_sys::ACameraCaptureSession = std::ptr::null_mut();
    let status = ndk_sys::ACameraDevice_createCaptureSession(
        device,
        container,
        &session_callbacks,
        &mut session,
    );

    if status.0 != 0 || session.is_null() {
        ndk_sys::ACaptureSessionOutputContainer_free(container);
        ndk_sys::ACaptureSessionOutput_free(session_output);
        return Err(format!("Failed to create capture session: status {}", status.0));
    }

    Ok((container, session_output, session))
}

#[cfg(target_os = "android")]
pub(crate) unsafe fn create_preview_request(
    device: *mut ndk_sys::ACameraDevice,
    window: *mut ndk_sys::ANativeWindow,
    session: *mut ndk_sys::ACameraCaptureSession,
    fps_range: (i32, i32),
) -> Result<(*mut ndk_sys::ACameraOutputTarget, *mut ndk_sys::ACaptureRequest), String> {
    let mut request: *mut ndk_sys::ACaptureRequest = std::ptr::null_mut();
    let status = ndk_sys::ACameraDevice_createCaptureRequest(
        device,
        ndk_sys::ACameraDevice_request_template::TEMPLATE_PREVIEW,
        &mut request,
    );

    if status.0 != 0 || request.is_null() {
        return Err(format!("Failed to create capture request: status {}", status.0));
    }

    let mut output_target: *mut ndk_sys::ACameraOutputTarget = std::ptr::null_mut();
    let tgt_status = ndk_sys::ACameraOutputTarget_create(
        window as *mut ndk_sys::ACameraWindowType,
        &mut output_target,
    );
    if tgt_status.0 != 0 || output_target.is_null() {
        ndk_sys::ACaptureRequest_free(request);
        return Err(format!(
            "Failed to create camera output target: status {}",
            tgt_status.0
        ));
    }
    let add_tgt_status = ndk_sys::ACaptureRequest_addTarget(request, output_target);
    if add_tgt_status.0 != 0 {
        ndk_sys::ACameraOutputTarget_free(output_target);
        ndk_sys::ACaptureRequest_free(request);
        return Err(format!(
            "Failed to add output target to capture request: status {}",
            add_tgt_status.0
        ));
    }

    let ctrl_mode = ndk_sys::acamera_metadata_enum_acamera_control_mode::ACAMERA_CONTROL_MODE_AUTO.0 as u8;
    ndk_sys::ACaptureRequest_setEntry_u8(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_MODE.0, 1, &ctrl_mode);

    let af_mode = ndk_sys::acamera_metadata_enum_acamera_control_af_mode::ACAMERA_CONTROL_AF_MODE_CONTINUOUS_PICTURE.0 as u8;
    ndk_sys::ACaptureRequest_setEntry_u8(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AF_MODE.0, 1, &af_mode);

    let ae_mode = ndk_sys::acamera_metadata_enum_acamera_control_ae_mode::ACAMERA_CONTROL_AE_MODE_ON.0 as u8;
    ndk_sys::ACaptureRequest_setEntry_u8(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AE_MODE.0, 1, &ae_mode);

    let antibanding = ndk_sys::acamera_metadata_enum_acamera_control_ae_antibanding_mode::ACAMERA_CONTROL_AE_ANTIBANDING_MODE_AUTO.0 as u8;
    ndk_sys::ACaptureRequest_setEntry_u8(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AE_ANTIBANDING_MODE.0, 1, &antibanding);

    let awb_mode = ndk_sys::acamera_metadata_enum_acamera_control_awb_mode::ACAMERA_CONTROL_AWB_MODE_AUTO.0 as u8;
    ndk_sys::ACaptureRequest_setEntry_u8(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AWB_MODE.0, 1, &awb_mode);

    let target_fps = [fps_range.0, fps_range.1];
    ndk_sys::ACaptureRequest_setEntry_i32(request, ndk_sys::acamera_metadata_tag::ACAMERA_CONTROL_AE_TARGET_FPS_RANGE.0, 2, target_fps.as_ptr());

    let req_status = ndk_sys::ACameraCaptureSession_setRepeatingRequest(
        session,
        std::ptr::null_mut(),
        1,
        &mut request,
        std::ptr::null_mut(),
    );
    if req_status.0 != 0 {
        log_android(&format!("ERROR: setRepeatingRequest returned status: {}", req_status.0));
        ndk_sys::ACameraOutputTarget_free(output_target);
        ndk_sys::ACaptureRequest_free(request);
        return Err(format!(
            "Failed to start camera repeating preview request: status {}",
            req_status.0
        ));
    }

    Ok((output_target, request))
}

