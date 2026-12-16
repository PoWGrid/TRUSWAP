// --- Clipboard, URL & Navigation Utilities ---

async function copyToClipboard(text, successMsg) {
  if (!text) return;

  const isAndroidApk = navigator.userAgent.includes('TRUSWAP_APK');
  const isAndroid = isAndroidApk || /Android/i.test(navigator.userAgent);

  // 0. Sync to native Android clipboard via WebSocket when running inside TRUSWAP_APK
  if (isAndroidApk && typeof sendSocketAction === 'function') {
    try {
      await sendSocketAction('set_clipboard', { text });
      showToast(successMsg);
      return;
    } catch (e) {
      console.warn("Android native set_clipboard failed, falling back:", e);
    }
  }

  // 1. Try modern Clipboard API if in secure context
  if (navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      showToast(successMsg);
      return;
    } catch (e) {
      console.warn("Clipboard API failed, falling back to execCommand:", e);
    }
  }

  // 2. Universal fallback for non-localhost HTTP / LAN IP
  try {
    const textArea = document.createElement("textarea");
    textArea.value = text;
    textArea.style.position = "fixed";
    textArea.style.left = "-9999px";
    textArea.style.top = "-9999px";
    textArea.setAttribute("readonly", "");
    document.body.appendChild(textArea);
    let successful = false;
    try {
      textArea.focus({ preventScroll: true });
      textArea.select();
      textArea.setSelectionRange(0, text.length);
      successful = document.execCommand("copy");
    } finally {
      if (textArea.parentNode) {
        document.body.removeChild(textArea);
      }
    }
    if (successful) {
      showToast(successMsg);
      return;
    }
  } catch (err) {
    console.error("execCommand copy failed:", err);
  }

  // 3. Mini-modal prompt fallback if all else fails
  const promptMsg = isAndroid
    ? "Tap and hold text below to copy manually:"
    : "Copy to clipboard: Ctrl+C, Enter";
  showMiniPrompt(promptMsg, text, "Copy to Clipboard", "");
}

function hexToBytes(hex) {
  let bytes = [];
  for (let c = 0; c < hex.length; c += 2)
    bytes.push(parseInt(hex.substr(c, 2), 16));
  return new Uint8Array(bytes);
}

// --- External URL Dispatcher (Safe Native System Browser Opening) ---
function isExternalUrl(url) {
  if (!url || typeof url !== 'string') return false;
  if (!/^https?:\/\//i.test(url)) return false;
  try {
    const parsed = new URL(url, window.location.href);
    const host = parsed.hostname;
    const isLocal = host === '127.0.0.1' || host === 'localhost' || host === window.location.hostname;
    return !isLocal;
  } catch (_) {
    return false;
  }
}

const _nativeWindowOpen = typeof window !== 'undefined' ? window.open : null;

function openExternalUrl(url) {
  if (!url) return;

  const isAndroid = navigator.userAgent.includes('TRUSWAP_APK') || /Android/i.test(navigator.userAgent);
  if (!isAndroid) {
    if (_nativeWindowOpen) {
      _nativeWindowOpen.call(window, url, '_blank', 'noopener,noreferrer');
    }
    return;
  }

  // 1. Dispatch over local WebSocket if active (Android APK WebView)
  const activeWs = window.ws || window.truswapSocket;
  if (typeof sendSocketAction === 'function' && activeWs && activeWs.readyState === WebSocket.OPEN) {
    sendSocketAction('open_browser', { url }).catch(e => {
      console.warn("[ExternalUrl] WS open_browser error, falling back to REST/native:", e);
      fallbackOpen(url);
    });
    return;
  }

  fallbackOpen(url);
}

function fallbackOpen(url) {
  try {
    const tok = window.SERVER_SESSION_TOKEN || (typeof sessionToken !== 'undefined' ? sessionToken : '') || window.sessionToken || "";
    fetch('/api/open_browser', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Session-Token': tok
      },
      body: JSON.stringify({ url: url })
    }).catch(e => {
      console.warn("[ExternalUrl] REST open_browser error:", e);
      if (_nativeWindowOpen) _nativeWindowOpen.call(window, url, '_blank', 'noopener,noreferrer');
    });
  } catch (_) {
    if (_nativeWindowOpen) _nativeWindowOpen.call(window, url, '_blank', 'noopener,noreferrer');
  }
}
window.openExternalUrl = openExternalUrl;

// Monkey-patch window.open to safeguard any dynamic script calls on Android APK
window.open = function(url, target, features) {
  const isAndroid = navigator.userAgent.includes('TRUSWAP_APK') || /Android/i.test(navigator.userAgent);
  if (isAndroid && isExternalUrl(url)) {
    openExternalUrl(url);
    return { closed: false };
  }
  return _nativeWindowOpen ? _nativeWindowOpen.call(window, url, target, features) : null;
};

// Global capture-phase click listener: on Android APK intercept external links to trigger system browser Intent
document.addEventListener('click', function(e) {
  const link = e.target.closest('a');
  if (!link) return;

  const rawHref = link.getAttribute('href');
  if (!rawHref || rawHref.startsWith('#') || rawHref.startsWith('javascript:')) {
    return;
  }

  const href = link.href;
  if (isExternalUrl(href)) {
    const isAndroid = navigator.userAgent.includes('TRUSWAP_APK') || /Android/i.test(navigator.userAgent);
    if (isAndroid) {
      e.preventDefault();
      e.stopPropagation();
      openExternalUrl(href);
    }
  }
}, true);

