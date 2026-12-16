// --- Application Lifecycle & UI Event Handlers ---
window.addEventListener('DOMContentLoaded', () => {
  const urlParams = new URLSearchParams(window.location.search);
  const urlToken = urlParams.get('token');
  const hadUrlTokParam = urlParams.has('token') || urlParams.has('init_token');
  if (window.SERVER_SESSION_TOKEN && window.SERVER_SESSION_TOKEN.length > 0) {
    sessionToken = window.SERVER_SESSION_TOKEN;
    window.sessionToken = sessionToken;
    try { sessionStorage.setItem('truswap_session_token', sessionToken); } catch (e) { }
  } else if (urlToken && urlToken.length > 0) {
    sessionToken = urlToken;
    window.sessionToken = sessionToken;
    try { sessionStorage.setItem('truswap_session_token', urlToken); } catch (e) { }
  } else {
    try {
      const storedTok = sessionStorage.getItem('truswap_session_token');
      if (storedTok && storedTok.length > 0) {
        sessionToken = storedTok;
        window.sessionToken = sessionToken;
      }
    } catch (e) { }
  }
  if (hadUrlTokParam) {
    try { window.history.replaceState({}, document.title, window.location.pathname); } catch (e) { }
  }
  try { localStorage.removeItem('truswap_cached_balances'); } catch (e) {}
  initWebSocket();

  // Safety fallback for startup overlay
  setTimeout(() => {
    const startupOverlay = document.getElementById('app-startup-overlay');
    if (startupOverlay && !startupOverlay.classList.contains('hidden')) {
      startupOverlay.classList.add('hidden');
      setTimeout(() => startupOverlay.remove(), 400);
    }
    try { sessionStorage.setItem('truswap_booted', '1'); } catch (e) {}
  }, 2500);
  // Screen Wake Lock API to prevent screen timeout / sleep while active
  let wakeLock = null;
  const acquireWakeLock = async () => {
    try {
      if ('wakeLock' in navigator) {
        wakeLock = await navigator.wakeLock.request('screen');
        console.log('[TRUSWAP-POWER] Screen Wake Lock acquired');
        wakeLock.addEventListener('release', () => {
          console.log('[TRUSWAP-POWER] Screen Wake Lock released');
        });
      }
    } catch (e) {
      console.warn('[TRUSWAP-POWER] Screen Wake Lock failed:', e);
    }
  };
  acquireWakeLock();
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
      acquireWakeLock();
    }
  });

  // Strict backdrop close for Vault Modal: only close if click starts AND ends on backdrop
  const vaultModalEl = document.getElementById('vault-modal');
  if (vaultModalEl) {
    let isBackdropMouseDown = false;
    let isBackdropTouchStart = false;

    vaultModalEl.addEventListener('wheel', (e) => {
      if (e.target === vaultModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    vaultModalEl.addEventListener('mousedown', (e) => {
      isBackdropMouseDown = (e.button === 0 && e.target === vaultModalEl);
    });

    vaultModalEl.addEventListener('mouseup', (e) => {
      if (isBackdropMouseDown && e.button === 0 && e.target === vaultModalEl) {
        closeVaultModal();
      }
      isBackdropMouseDown = false;
    });

    vaultModalEl.addEventListener('touchstart', (e) => {
      isBackdropTouchStart = (e.target === vaultModalEl);
    }, { passive: true });

    vaultModalEl.addEventListener('touchend', (e) => {
      if (isBackdropTouchStart && e.target === vaultModalEl) {
        closeVaultModal();
      }
      isBackdropTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isBackdropMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isBackdropTouchStart = false;
    });
  }

  // Strict backdrop close for Base Vault Modal
  const baseModalEl = document.getElementById('base-vault-modal');
  if (baseModalEl) {
    let isBaseMouseDown = false;
    let isBaseTouchStart = false;

    baseModalEl.addEventListener('wheel', (e) => {
      if (e.target === baseModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    baseModalEl.addEventListener('mousedown', (e) => {
      isBaseMouseDown = (e.button === 0 && e.target === baseModalEl);
    });

    baseModalEl.addEventListener('mouseup', (e) => {
      if (isBaseMouseDown && e.button === 0 && e.target === baseModalEl) {
        closeBaseModal();
      }
      isBaseMouseDown = false;
    });

    baseModalEl.addEventListener('touchstart', (e) => {
      isBaseTouchStart = (e.target === baseModalEl);
    }, { passive: true });

    baseModalEl.addEventListener('touchend', (e) => {
      if (isBaseTouchStart && e.target === baseModalEl) {
        closeBaseModal();
      }
      isBaseTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isBaseMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isBaseTouchStart = false;
    });
  }

  // Strict backdrop close for Solana Vault Modal
  const solanaModalEl = document.getElementById('solana-vault-modal');
  if (solanaModalEl) {
    let isSolMouseDown = false;
    let isSolTouchStart = false;

    solanaModalEl.addEventListener('wheel', (e) => {
      if (e.target === solanaModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    solanaModalEl.addEventListener('mousedown', (e) => {
      isSolMouseDown = (e.button === 0 && e.target === solanaModalEl);
    });

    solanaModalEl.addEventListener('mouseup', (e) => {
      if (isSolMouseDown && e.button === 0 && e.target === solanaModalEl) {
        if (typeof closeSolanaModal === 'function') closeSolanaModal();
      }
      isSolMouseDown = false;
    });

    solanaModalEl.addEventListener('touchstart', (e) => {
      isSolTouchStart = (e.target === solanaModalEl);
    }, { passive: true });

    solanaModalEl.addEventListener('touchend', (e) => {
      if (isSolTouchStart && e.target === solanaModalEl) {
        if (typeof closeSolanaModal === 'function') closeSolanaModal();
      }
      isSolTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isSolMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isSolTouchStart = false;
    });
  }

