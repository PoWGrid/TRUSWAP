function onQrSuccess(rawCode, allowWhenCameraInactive) {
  const modal = document.getElementById('qr-scanner-modal');
  const modalVisible = Boolean(modal && modal.style.display !== 'none');
  if (!modalVisible || (!_qrState.active && !allowWhenCameraInactive)) return;
  _qrState.active = false;

  playQrBeep();

  const cleaned = cleanCryptoAddress(rawCode);
  const targetInput = document.getElementById(_qrState.targetInputId);
  if (targetInput) {
    targetInput.value = cleaned;
    targetInput.dispatchEvent(new Event('input', { bubbles: true }));
    targetInput.dispatchEvent(new Event('change', { bubbles: true }));
    targetInput.focus();
  }

  // Close scanner immediately as requested by user
  closeQrScanner();

  const short = cleaned.length > 14 ? `${cleaned.slice(0, 6)}...${cleaned.slice(-4)}` : cleaned;
  showToast(`✓ Scanned: ${short}`, 'success');
}

function openQrScanner(targetInputId, networkLabel) {
  _qrState.targetInputId = targetInputId;
  _qrState.active = true;
  const badge = document.getElementById('qr-target-badge');
  if (badge) badge.innerText = networkLabel || 'Address';

  const modal = document.getElementById('qr-scanner-modal');
  if (modal) modal.style.display = 'flex';

  if ('BarcodeDetector' in window) {
    try {
      _qrState.barcodeDetector = new BarcodeDetector({ formats: ['qr_code'] });
    } catch (e) {
      _qrState.barcodeDetector = null;
    }
  } else {
    _qrState.barcodeDetector = null;
  }

  startQrCamera();
}

function closeQrScanner() {
  _qrState.active = false;
  _qrState.sessionId = (_qrState.sessionId || 0) + 1;
  stopQrCameraTracks();
  if (typeof sendSocketAction === 'function') {
    sendSocketAction('stop_qr_scan').catch(() => {});
  }
  const modal = document.getElementById('qr-scanner-modal');
  if (modal) modal.style.display = 'none';
  const fileInput = document.getElementById('qr-file-input');
  if (fileInput) fileInput.value = '';
}

function retryQrCamera() {
  startQrCamera();
}

function flipQrCamera() {
  _qrState.facingMode = (_qrState.facingMode === 'environment') ? 'user' : 'environment';
  const flipBtn = document.getElementById('qr-btn-flip');
  if (flipBtn) {
    flipBtn.classList.toggle('active', _qrState.facingMode === 'user');
  }
  startQrCamera();
}

async function toggleQrTorch() {
  if (!_qrState.track) return;
  try {
    _qrState.torch = !_qrState.torch;
    await _qrState.track.applyConstraints({
      advanced: [{ torch: _qrState.torch }]
    });
    const torchBtn = document.getElementById('qr-btn-torch');
    if (torchBtn) {
      torchBtn.classList.toggle('active', _qrState.torch);
    }
  } catch (e) {
    console.warn("Torch toggle failed:", e);
  }
}

function triggerQrFileInput() {
  const fileInput = document.getElementById('qr-file-input');
  if (fileInput) {
    fileInput.value = '';
    fileInput.click();
  }
}

async function pasteQrFromClipboard() {
  let text = '';
  if (typeof sendSocketAction === 'function') {
    try {
      const res = await sendSocketAction('get_clipboard');
      if (res && res.text) text = res.text;
    } catch (e) {}
  }
  if (!text && navigator.clipboard && navigator.clipboard.readText) {
    try {
      text = await navigator.clipboard.readText();
    } catch (e) {}
  }

  if (text && text.trim()) {
    onQrSuccess(text.trim(), true);
    return;
  }

  // Check if clipboard contains image data
  if (navigator.clipboard && navigator.clipboard.read) {
    try {
      const items = await navigator.clipboard.read();
      for (const item of items) {
        for (const type of item.types) {
          if (type.startsWith('image/')) {
            const blob = await item.getType(type);
            const fakeEvent = { target: { files: [blob] } };
            onQrFileSelected(fakeEvent);
            return;
          }
        }
      }
    } catch (e) {}
  }

  showToast("Clipboard is empty or does not contain an address", "warning");
}

function onQrFileSelected(event) {
  const file = (event && event.target && event.target.files && event.target.files[0]) || (event && event.file);
  if (!file) return;

  const reader = new FileReader();
  reader.onload = function(e) {
    const img = new Image();
    img.onload = async function() {
      const canvas = document.getElementById('qr-canvas') || document.createElement('canvas');
      let w = img.width;
      let h = img.height;
      const maxDim = 1200;
      if (w > maxDim || h > maxDim) {
        if (w > h) {
          h = Math.round((h * maxDim) / w);
          w = maxDim;
        } else {
          w = Math.round((w * maxDim) / h);
          h = maxDim;
        }
      }
      canvas.width = w;
      canvas.height = h;
      const ctx = canvas.getContext('2d');
      ctx.drawImage(img, 0, 0, w, h);

      let code = null;

      // 1. Try BarcodeDetector
      if (_qrState.barcodeDetector) {
        try {
          const barcodes = await _qrState.barcodeDetector.detect(canvas);
          if (barcodes && barcodes.length > 0 && barcodes[0].rawValue) {
            code = barcodes[0].rawValue;
          }
        } catch (err) {}
      }

      // 2. Try jsQR
      if (!code && window.jsQR) {
        try {
          const imgData = ctx.getImageData(0, 0, canvas.width, canvas.height);
          const result = window.jsQR(imgData.data, imgData.width, imgData.height, {
            inversionAttempts: "attemptBoth",
          });
          if (result && result.data) {
            code = result.data;
          }
        } catch (err) {}
      }

      if (code) {
        onQrSuccess(code, true);
      } else {
        showToast("No QR code found in this image", "warning");
      }
    };
    img.src = e.target.result;
  };
  reader.readAsDataURL(file);
}

function onQrModalBackdropClick(event) {
  if (event.target && event.target.id === 'qr-scanner-modal') {
    closeQrScanner();
  }
}

document.addEventListener('keydown', (e) => {
  const modal = document.getElementById('qr-scanner-modal');
  const modalVisible = modal && modal.style.display !== 'none';
  if (e.key === 'Escape' && (_qrState.active || modalVisible)) {
    closeQrScanner();
  }
});

// Global exports for inline HTML onclick handlers
window.openVaultModal = openVaultModal;
window.closeVaultModal = closeVaultModal;
window.switchVaultTab = switchVaultTab;
window.copyTruAddress = copyTruAddress;
window.copyBaseAddress = copyBaseAddress;
window.copySolanaAddress = copySolanaAddress;
window.setMaxWithdraw = setMaxWithdraw;
window.setWithdrawPercent = setWithdrawPercent;
window.submitVaultWithdraw = submitVaultWithdraw;
window.copyExportField = copyExportField;
window.toggleExportReveal = toggleExportReveal;
window.openBaseModal = openBaseModal;
window.closeBaseModal = closeBaseModal;
window.switchBaseTab = switchBaseTab;
window.renderBaseQrCode = renderBaseQrCode;
window.setBaseWithdrawAsset = setBaseWithdrawAsset;
window.setBaseWithdrawPercent = setBaseWithdrawPercent;
window.setBaseWithdrawMax = setBaseWithdrawMax;
window.validateBaseWithdrawInput = validateBaseWithdrawInput;
window.submitBaseWithdraw = submitBaseWithdraw;
window.submitBasePendingWithdraw = submitBasePendingWithdraw;
window.submitSolanaWithdraw = submitSolanaWithdraw;
window.submitSolanaPendingWithdraw = submitSolanaPendingWithdraw;
window.fetchBaseExport = fetchBaseExport;
window.renderBaseExport = renderBaseExport;
window.toggleBaseExportReveal = toggleBaseExportReveal;
window.copyBaseExportField = copyBaseExportField;
window.fetchBaseGasEstimate = fetchBaseGasEstimate;

// Export QR and Paste functions
window.cleanCryptoAddress = cleanCryptoAddress;
window.pasteAddress = pasteAddress;
window.openQrScanner = openQrScanner;
window.closeQrScanner = closeQrScanner;
window.onQrSuccess = onQrSuccess;
window.retryQrCamera = retryQrCamera;
window.flipQrCamera = flipQrCamera;
window.toggleQrTorch = toggleQrTorch;
window.triggerQrFileInput = triggerQrFileInput;
window.pasteQrFromClipboard = pasteQrFromClipboard;
window.onQrFileSelected = onQrFileSelected;
window.onQrModalBackdropClick = onQrModalBackdropClick;

