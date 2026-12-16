function stopQrCameraTracks() {
  if (_qrState.animId) {
    cancelAnimationFrame(_qrState.animId);
    _qrState.animId = null;
  }
  if (_qrState.stream) {
    try {
      _qrState.stream.getTracks().forEach(t => t.stop());
    } catch (e) {}
    _qrState.stream = null;
  }
  _qrState.track = null;
  _qrState.torch = false;
  const video = document.getElementById('qr-video');
  if (video) {
    video.srcObject = null;
    video.style.display = 'block';
  }
  const streamImg = document.getElementById('qr-camera-stream');
  if (streamImg) {
    streamImg.style.display = 'none';
    streamImg.src = '';
  }
}

async function startQrCamera() {
  stopQrCameraTracks();
  const mySession = ++_qrState.sessionId;
  _qrState.active = true;
  const video = document.getElementById('qr-video');
  const streamImg = document.getElementById('qr-camera-stream');
  const loadingEl = document.getElementById('qr-loading-overlay');
  const errorEl = document.getElementById('qr-error-overlay');
  const torchBtn = document.getElementById('qr-btn-torch');
  const vf = document.querySelector('.qr-viewfinder');

  if (vf) vf.classList.remove('qr-success-pulse');
  if (loadingEl) loadingEl.style.display = 'flex';
  if (errorEl) errorEl.style.display = 'none';

  const isStale = () => !_qrState.active || _qrState.sessionId !== mySession;

  // Request Android camera permission and open WebView QR camera gate before getUserMedia
  if (typeof sendSocketAction === 'function') {
    try {
      const permRes = await sendSocketAction('ensure_camera_permission');
      if (isStale()) return;
      if (permRes && permRes.granted === false) {
        if (loadingEl) loadingEl.style.display = 'none';
        if (errorEl) {
          errorEl.style.display = 'flex';
          const errText = document.getElementById('qr-error-text');
          if (errText) {
            errText.innerText = "Camera permission required — allow camera access and tap Retry.";
          }
        }
        return;
      }
    } catch (e) {
      if (isStale()) return;
    }
  }

  // 1. Try native WebRTC getUserMedia first (supported directly by TruChromeClient with automatic permission granting)
  if (navigator.mediaDevices && navigator.mediaDevices.getUserMedia) {
    try {
      const constraints = {
        video: {
          facingMode: { ideal: _qrState.facingMode },
          width: { ideal: 1280 },
          height: { ideal: 720 },
        },
        audio: false,
      };
      const stream = await navigator.mediaDevices.getUserMedia(constraints);
      if (isStale()) {
        try { stream.getTracks().forEach(t => t.stop()); } catch (e) {}
        return;
      }
      _qrState.stream = stream;
      _qrState.track = stream.getVideoTracks()[0] || null;

      if (_qrState.track && typeof _qrState.track.getCapabilities === 'function') {
        const caps = _qrState.track.getCapabilities();
        if (caps && caps.torch) {
          if (torchBtn) torchBtn.style.display = 'inline-flex';
        } else {
          if (torchBtn) torchBtn.style.display = 'none';
        }
      } else {
        if (torchBtn) torchBtn.style.display = 'none';
      }

      if (video) {
        video.style.display = 'block';
        video.srcObject = stream;
        await video.play();
        if (isStale()) {
          stopQrCameraTracks();
          return;
        }
      }
      if (streamImg) streamImg.style.display = 'none';
      if (loadingEl) loadingEl.style.display = 'none';
      _qrState.active = true;
      _qrState.animId = requestAnimationFrame(qrScanLoop);
      return;
    } catch (err) {
      if (isStale()) return;
      console.warn("WebRTC camera stream failed, falling back to native:", err);
    }
  }

  // 2. Fallback to native Rust NDK Camera2 scanner on Android
  const isAndroid = /android/i.test(navigator.userAgent || '');
  if (isAndroid && typeof sendSocketAction === 'function') {
    if (isStale()) return;
    _qrState.active = true;
    try {
      await sendSocketAction('start_qr_scan', { facing: _qrState.facingMode });
      if (isStale()) {
        sendSocketAction('stop_qr_scan').catch(() => {});
      }
      return;
    } catch (nativeErr) {
      if (isStale()) return;
      _qrState.active = false;
      console.warn("Native camera failed:", nativeErr);
      if (loadingEl) loadingEl.style.display = 'none';
      if (errorEl) {
        errorEl.style.display = 'flex';
        const errText = document.getElementById('qr-error-text');
        if (errText) {
          errText.innerText = (nativeErr && nativeErr.message) || "Camera unavailable. You can upload an image or paste below.";
        }
      }
      return;
    }
  }

  if (isStale()) return;
  if (loadingEl) loadingEl.style.display = 'none';
  if (errorEl) {
    errorEl.style.display = 'flex';
    const errText = document.getElementById('qr-error-text');
    if (errText) {
      errText.innerText = "Camera unavailable. You can upload an image or paste below.";
    }
  }
}

async function qrScanLoop() {
  if (!_qrState.active) return;
  const video = document.getElementById('qr-video');
  const canvas = document.getElementById('qr-canvas');
  if (!video || !canvas) return;

  if (video.readyState === video.HAVE_ENOUGH_DATA) {
    let code = null;

    // 1. Try native BarcodeDetector if available
    if (_qrState.barcodeDetector) {
      try {
        const barcodes = await _qrState.barcodeDetector.detect(video);
        if (barcodes && barcodes.length > 0 && barcodes[0].rawValue) {
          code = barcodes[0].rawValue;
        }
      } catch (e) {
        // Fallback to jsQR
      }
    }

    // 2. Fallback to jsQR on canvas
    if (!code && window.jsQR) {
      try {
        const ctx = canvas.getContext('2d', { willReadFrequently: true });
        if (canvas.width !== video.videoWidth || canvas.height !== video.videoHeight) {
          canvas.width = video.videoWidth || 640;
          canvas.height = video.videoHeight || 480;
        }
        ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
        const imgData = ctx.getImageData(0, 0, canvas.width, canvas.height);
        const result = window.jsQR(imgData.data, imgData.width, imgData.height, {
          inversionAttempts: "dontInvert",
        });
        if (result && result.data) {
          code = result.data;
        }
      } catch (e) {}
    }

    if (code) {
      onQrSuccess(code);
      return;
    }
  }

  if (_qrState.active) {
    _qrState.animId = requestAnimationFrame(qrScanLoop);
  }
}

