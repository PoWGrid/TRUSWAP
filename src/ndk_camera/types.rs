use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraFacing {
    Back,
    Front,
}

static ACTIVE_QR_SCANNER: OnceLock<Mutex<Option<Arc<AtomicBool>>>> = OnceLock::new();

fn active_slot() -> &'static Mutex<Option<Arc<AtomicBool>>> {
    ACTIVE_QR_SCANNER.get_or_init(|| Mutex::new(None))
}

/// Stops any currently running process-wide NDK QR scanner and resets the Android QR-active flag.
pub fn stop_active_qr_scanner() {
    if let Ok(mut slot) = active_slot().lock() {
        if let Some(prev) = slot.take() {
            prev.store(true, Ordering::SeqCst);
        }
    }
    crate::android::set_qr_scan_active(false);
}

pub struct ScannerHandle {
    stop_signal: Arc<AtomicBool>,
}

impl ScannerHandle {
    pub fn new(stop_signal: Arc<AtomicBool>) -> Self {
        if let Ok(mut slot) = active_slot().lock() {
            if let Some(prev) = slot.replace(stop_signal.clone()) {
                prev.store(true, Ordering::SeqCst);
            }
        }
        Self { stop_signal }
    }

    pub fn stop(&self) {
        self.stop_signal.store(true, Ordering::SeqCst);
        let mut was_active = false;
        if let Ok(mut slot) = active_slot().lock() {
            if slot
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.stop_signal))
            {
                slot.take();
                was_active = true;
            }
        }
        if was_active {
            crate::android::set_qr_scan_active(false);
        }
    }
}

impl Drop for ScannerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

