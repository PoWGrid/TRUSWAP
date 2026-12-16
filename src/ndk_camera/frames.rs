#[cfg(target_os = "android")]
use base64::Engine;

#[cfg(target_os = "android")]
pub(crate) fn rotate_y_plane_to_portrait(
    y_slice: &[u8],
    rot_luma: &mut [u8],
    w: usize,
    pw: usize,
    ph: usize,
    s_y: usize,
    is_front: bool,
) {
    for dy in 0..ph {
        let sx = if is_front { (w - 1) - dy } else { dy };
        let row_out = dy * pw;
        for dx in 0..pw {
            let sy = (pw - 1) - dx;
            rot_luma[row_out + dx] = *y_slice.get(sy * s_y + sx).unwrap_or(&0);
        }
    }
}

#[cfg(target_os = "android")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_yuv_to_preview_rgb(
    y_slice: &[u8],
    u_slice: &[u8],
    v_slice: &[u8],
    preview_rgb: &mut [u8],
    has_chroma: bool,
    w: usize,
    pw: usize,
    preview_w: usize,
    preview_h: usize,
    s_y: usize,
    s_u: usize,
    s_v: usize,
    p_u: usize,
    p_v: usize,
    is_front: bool,
) {
    for p_dy in 0..preview_h {
        let dy = p_dy * 2;
        let sx = if is_front { (w - 1) - dy } else { dy };
        let uv_x = sx / 2;
        let row_rgb_out = p_dy * preview_w * 3;

        for p_dx in 0..preview_w {
            let dx = p_dx * 2;
            let sy = (pw - 1) - dx;
            let uv_y = sy / 2;

            let y_val = *y_slice.get(sy * s_y + sx).unwrap_or(&0);

            let (r_add, g_sub, b_add) = if has_chroma {
                let u_idx = uv_y * s_u + uv_x * p_u;
                let v_idx = uv_y * s_v + uv_x * p_v;
                let u_val = *u_slice.get(u_idx).unwrap_or(&128) as i32 - 128;
                let v_val = *v_slice.get(v_idx).unwrap_or(&128) as i32 - 128;
                ((409 * v_val) >> 8, (100 * u_val + 208 * v_val) >> 8, (516 * u_val) >> 8)
            } else {
                (0, 0, 0)
            };

            let y_scaled = (298 * (y_val as i32 - 16) + 128) >> 8;
            let r = (y_scaled + r_add).clamp(0, 255) as u8;
            let g = (y_scaled - g_sub).clamp(0, 255) as u8;
            let b = (y_scaled + b_add).clamp(0, 255) as u8;

            let rgb_idx = row_rgb_out + p_dx * 3;
            preview_rgb[rgb_idx] = r;
            preview_rgb[rgb_idx + 1] = g;
            preview_rgb[rgb_idx + 2] = b;
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) fn encode_preview_jpeg(
    preview_rgb: &[u8],
    preview_w: usize,
    preview_h: usize,
) -> Option<String> {
    let mut jpeg_bytes = Vec::with_capacity(32768);
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg_bytes, 72);
    if encoder.encode(preview_rgb, preview_w as u16, preview_h as u16, jpeg_encoder::ColorType::Rgb).is_ok() {
        Some(format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes)
        ))
    } else {
        None
    }
}

