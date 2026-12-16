#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "android")]
use std::sync::mpsc::Receiver;
#[cfg(target_os = "android")]
use std::sync::Arc;
#[cfg(target_os = "android")]
use super::device::log_android;

#[cfg(target_os = "android")]
pub(crate) fn spawn_qr_worker<FCode>(
    scan_rx: Receiver<Vec<u8>>,
    pw: usize,
    ph: usize,
    stop_signal: Arc<AtomicBool>,
    worker_busy: Arc<AtomicBool>,
    on_code: Arc<FCode>,
) where
    FCode: Fn(String) + Send + Sync + 'static,
{
    std::thread::Builder::new()
        .name("tru-qr-worker".into())
        .spawn(move || {
            while let Ok(frame) = scan_rx.recv() {
                if stop_signal.load(Ordering::SeqCst) {
                    worker_busy.store(false, Ordering::Release);
                    break;
                }

                let mut detected = None;

                // Pass 1: Center High-Resolution 1:1 Crop (720x720 native pixels)
                let cw = 720.min(pw);
                let ch = 720.min(ph);
                let cx0 = (pw - cw) / 2;
                let cy0 = (ph - ch) / 2;

                let mut prep_center = rqrr::PreparedImage::prepare_from_greyscale(cw, ch, |x, y| {
                    frame[(cy0 + y) * pw + (cx0 + x)]
                });
                for grid in prep_center.detect_grids() {
                    if let Ok((_meta, text)) = grid.decode() {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            detected = Some(trimmed.to_string());
                            break;
                        }
                    }
                }

                // Pass 2: Center High-Resolution Inverted (white on dark QR on screens)
                if detected.is_none() && !stop_signal.load(Ordering::Relaxed) {
                    let mut prep_center_inv = rqrr::PreparedImage::prepare_from_greyscale(cw, ch, |x, y| {
                        255 - frame[(cy0 + y) * pw + (cx0 + x)]
                    });
                    for grid in prep_center_inv.detect_grids() {
                        if let Ok((_meta, text)) = grid.decode() {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                detected = Some(trimmed.to_string());
                                break;
                            }
                        }
                    }
                }

                // Pass 3: 2x Subsampled Full Frame (for close-up 15-30cm QR codes)
                if detected.is_none() && !stop_signal.load(Ordering::Relaxed) {
                    let sw = pw / 2;
                    let sh = ph / 2;
                    let mut prep_sub = rqrr::PreparedImage::prepare_from_greyscale(sw, sh, |x, y| {
                        frame[(y * 2) * pw + (x * 2)]
                    });
                    for grid in prep_sub.detect_grids() {
                        if let Ok((_meta, text)) = grid.decode() {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                detected = Some(trimmed.to_string());
                                break;
                            }
                        }
                    }
                }

                // Pass 4: Inverted 2x Subsampled Full Frame
                if detected.is_none() && !stop_signal.load(Ordering::Relaxed) {
                    let sw = pw / 2;
                    let sh = ph / 2;
                    let mut prep_sub_inv = rqrr::PreparedImage::prepare_from_greyscale(sw, sh, |x, y| {
                        255 - frame[(y * 2) * pw + (x * 2)]
                    });
                    for grid in prep_sub_inv.detect_grids() {
                        if let Ok((_meta, text)) = grid.decode() {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                detected = Some(trimmed.to_string());
                                break;
                            }
                        }
                    }
                }

                if let Some(code) = detected {
                    // Only deliver callback if scanner was not already stopped concurrently.
                    if !stop_signal.swap(true, Ordering::SeqCst) {
                        log_android(&format!("✓ QR code recognized successfully from camera ({} chars)", code.len()));
                        on_code(code);
                    }
                    worker_busy.store(false, Ordering::Release);
                    break;
                }
                worker_busy.store(false, Ordering::Release);
            }
        })
        .ok();
}

