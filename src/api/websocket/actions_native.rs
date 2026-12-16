use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::mpsc::Sender;
use tracing::warn;

static QR_SCAN_SESSION_ID: AtomicU64 = AtomicU64::new(0);

pub async fn handle_native_action(
    action: &str,
    req_id: &str,
    val: &serde_json::Value,
    payload_val: &serde_json::Value,
    qr_scanner_handle: &mut Option<crate::ndk_camera::ScannerHandle>,
    out_tx: &Sender<String>,
) -> bool {
    match action {
        "ensure_camera_permission" => {
            let granted = crate::android::ensure_camera_permission();
            crate::android::set_qr_scan_active(granted);
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "ensure_camera_permission",
                    "req_id": req_id,
                    "granted": granted,
                    "success": true
                }
            }).to_string()).await;
            true
        }
        "start_qr_scan" => {
            let granted = crate::android::ensure_camera_permission();
            let session_id = QR_SCAN_SESSION_ID.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            if let Some(h) = qr_scanner_handle.take() {
                h.stop();
            }
            // Stop any scanner started by another WebSocket session before claiming camera hardware.
            crate::ndk_camera::stop_active_qr_scanner();
            crate::android::set_qr_scan_active(granted);
            if !granted {
                let _ = out_tx.send(serde_json::json!({
                    "type": "action_result",
                    "data": {
                        "action": "start_qr_scan",
                        "req_id": req_id,
                        "success": false,
                        "error": "Camera permission required — allow camera access and tap Retry."
                    }
                }).to_string()).await;
                return true;
            }
            let facing_str = payload_val.get("facing")
                .or_else(|| val.get("facing"))
                .and_then(|v| v.as_str())
                .unwrap_or("environment");
            let facing = if facing_str == "user" {
                crate::ndk_camera::CameraFacing::Front
            } else {
                crate::ndk_camera::CameraFacing::Back
            };

            let initial_zoom = payload_val.get("zoom")
                .or_else(|| val.get("zoom"))
                .and_then(|v| v.as_f64())
                .unwrap_or(1.5) as f32;
            crate::ndk_camera::set_zoom(initial_zoom);

            let out_code = out_tx.clone();
            let out_frame = out_tx.clone();
            let out_err = out_tx.clone();

            match crate::ndk_camera::start_qr_scanner(
                facing,
                move |code| {
                    if QR_SCAN_SESSION_ID.load(Ordering::SeqCst) != session_id {
                        return;
                    }
                    let _ = out_code.blocking_send(serde_json::json!({
                        "type": "qr_scanned",
                        "data": { "code": code }
                    }).to_string());
                },
                move |b64_frame| {
                    if QR_SCAN_SESSION_ID.load(Ordering::SeqCst) != session_id {
                        return;
                    }
                    // Leave channel headroom so preview frames never starve qr_scanned / action_result.
                    if out_frame.capacity() > 32 {
                        let _ = out_frame.try_send(serde_json::json!({
                            "type": "qr_frame",
                            "data": { "img": b64_frame }
                        }).to_string());
                    }
                },
                move |err_msg| {
                    if QR_SCAN_SESSION_ID.load(Ordering::SeqCst) != session_id {
                        return;
                    }
                    let _ = out_err.blocking_send(serde_json::json!({
                        "type": "qr_error",
                        "data": { "error": err_msg }
                    }).to_string());
                },
            ) {
                Ok(handle) => {
                    *qr_scanner_handle = Some(handle);
                    let _ = out_tx.send(serde_json::json!({
                        "type": "action_result",
                        "data": {
                            "action": "start_qr_scan",
                            "req_id": req_id,
                            "success": true
                        }
                    }).to_string()).await;
                }
                Err(e) => {
                    crate::android::set_qr_scan_active(false);
                    warn!("start_qr_scanner error: {}", e);
                    let _ = out_tx.send(serde_json::json!({
                        "type": "action_result",
                        "data": {
                            "action": "start_qr_scan",
                            "req_id": req_id,
                            "success": false,
                            "error": e
                        }
                    }).to_string()).await;
                }
            }
            true
        }
        "stop_qr_scan" => {
            QR_SCAN_SESSION_ID.fetch_add(1, Ordering::SeqCst);
            if let Some(h) = qr_scanner_handle.take() {
                h.stop();
            }
            crate::ndk_camera::stop_active_qr_scanner();
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "stop_qr_scan",
                    "req_id": req_id,
                    "success": true
                }
            }).to_string()).await;
            true
        }
        "set_qr_zoom" => {
            let zoom = payload_val.get("zoom")
                .or_else(|| val.get("zoom"))
                .and_then(|v| v.as_f64())
                .unwrap_or(1.5) as f32;
            crate::ndk_camera::set_zoom(zoom);
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "set_qr_zoom",
                    "req_id": req_id,
                    "success": true,
                    "zoom": zoom
                }
            }).to_string()).await;
            true
        }
        "get_clipboard" => {
            let text = crate::android::get_clipboard_text().unwrap_or_default();
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "get_clipboard",
                    "req_id": req_id,
                    "success": true,
                    "text": text
                }
            }).to_string()).await;
            true
        }
        "set_clipboard" => {
            let text = payload_val.get("text")
                .or_else(|| val.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let ok = crate::android::set_clipboard_text(text);
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "set_clipboard",
                    "req_id": req_id,
                    "success": ok
                }
            }).to_string()).await;
            true
        }
        "open_browser" | "open_url" => {
            let url = payload_val.get("url")
                .or_else(|| val.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let ok = if !url.is_empty() {
                crate::api::routes::handle_open_url_request(url)
            } else {
                false
            };
            let _ = out_tx.send(serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": "open_browser",
                    "req_id": req_id,
                    "success": ok,
                    "url": url
                }
            }).to_string()).await;
            true
        }
        "ping" => {
            let _ = out_tx.send(serde_json::json!({ "type": "pong" }).to_string()).await;
            true
        }
        _ => false,
    }
}

