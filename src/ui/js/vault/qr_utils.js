// --- Destination Address Helpers & QR Code Scanner ---

function cleanCryptoAddress(raw) {
  if (!raw) return '';
  let str = String(raw).trim();
  str = str.replace(/^["'`]|["'`]$/g, '');
  str = str.replace(/^(tru|ethereum|eth|base|solana|sol|web3):\/\//i, '');
  str = str.replace(/^(tru|ethereum|eth|base|solana|sol|web3):/i, '');
  if (str.includes('?')) {
    str = str.split('?')[0];
  }
  if (str.includes('@')) {
    str = str.split('@')[0];
  }
  return str.trim();
}

async function pasteAddress(inputId) {
  const input = document.getElementById(inputId);
  if (!input) return;

  let text = '';

  // 1. First attempt: Native Android Clipboard bridge via WebSocket (no permission popups/alerts)
  if (typeof sendSocketAction === 'function') {
    try {
      const res = await sendSocketAction('get_clipboard');
      if (res && res.text) {
        text = String(res.text).trim();
      }
    } catch (e) {
      console.warn("Native get_clipboard via socket failed:", e);
    }
  }

  // 2. Second attempt: Standard Async Clipboard API (for desktop browsers)
  if (!text && navigator.clipboard && navigator.clipboard.readText) {
    try {
      text = (await navigator.clipboard.readText() || '').trim();
    } catch (err) {
      console.warn("navigator.clipboard.readText blocked or unavailable:", err);
    }
  }

  if (!text) {
    showToast("Clipboard is empty. Copy an address first!", "warning");
    input.focus();
    return;
  }

  const cleaned = cleanCryptoAddress(text);
  if (!cleaned) {
    showToast("No valid address found in clipboard", "warning");
    input.focus();
    return;
  }

  input.value = cleaned;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.focus();
  const short = cleaned.length > 14 ? `${cleaned.slice(0, 6)}...${cleaned.slice(-4)}` : cleaned;
  showToast(`✓ Pasted: ${short}`, 'success');
}

var _qrState = {
  active: false,
  sessionId: 0,
  targetInputId: null,
  stream: null,
  animId: null,
  facingMode: 'environment',
  torch: false,
  track: null,
  barcodeDetector: null,
};

function playQrBeep() {
  try {
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(880, ctx.currentTime);
    osc.frequency.exponentialRampToValueAtTime(1320, ctx.currentTime + 0.08);
    gain.gain.setValueAtTime(0.12, ctx.currentTime);
    gain.gain.exponentialRampToValueAtTime(0.001, ctx.currentTime + 0.1);
    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start();
    osc.stop(ctx.currentTime + 0.1);
  } catch (e) {
    // Audio context may be restricted or unsupported
  }
}

