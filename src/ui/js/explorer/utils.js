// TRUSWAP Real-Time Blockchain Explorer Logic - Utilities & Navigation
try { sessionStorage.setItem('truswap_booted', '1'); } catch (e) {}
const EXPLORER_BASE = (typeof window !== 'undefined' && window.location && window.location.pathname.startsWith('/explorer')) ? '/explorer' : '';
let currentTipHeight = 0;
let lastSeenBlockHash = '';
let lastBlockTimestamp = 0;
let recentBlocksCache = [];
let mempoolTxsCache = [];
let minedTxsCache = [];

function escapeHtml(str) {
  if (str === null || str === undefined) return '';
  return String(str)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#039;');
}

function sanitizeIdentifier(str) {
  if (str === null || str === undefined) return '';
  return String(str).replace(/[^a-zA-Z0-9:_\-\.]/g, '');
}

function timeAgo(epochSec) {
  if (!epochSec || epochSec === 0) return 'Just now';
  const now = Math.floor(Date.now() / 1000);
  const diff = Math.max(0, now - epochSec);
  if (diff < 5) return 'Just now';
  if (diff < 60) return `${diff}s ago`;
  const mins = Math.floor(diff / 60);
  if (mins < 60) return `${mins}m ${diff % 60}s ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ${mins % 60}m ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}

let toastDismissTimer = null;
let toastCurrentDuration = 3500;

function hideToast() {
  const el = document.getElementById('toast-msg');
  if (toastDismissTimer) {
    clearTimeout(toastDismissTimer);
    toastDismissTimer = null;
  }
  if (!el) return;
  el.className = 'toast-msg explorer-toast';
  if (typeof el.hidePopover === 'function') {
    try {
      if (el.matches(':popover-open')) el.hidePopover();
    } catch (_) {}
  }
}

function scheduleToastDismiss(ms) {
  if (toastDismissTimer) clearTimeout(toastDismissTimer);
  toastDismissTimer = setTimeout(() => {
    const el = document.getElementById('toast-msg');
    if (el && el.matches(':focus-within, :hover')) {
      scheduleToastDismiss(1500);
      return;
    }
    hideToast();
  }, ms);
}

function showToast(msg, type = 'info') {
  const el = document.getElementById('toast-msg');
  if (!el) return;
  const safeType = ['info', 'success', 'warning', 'error'].includes(type) ? type : 'info';
  const textEl = document.getElementById('toast-msg-text');
  if (textEl) {
    textEl.textContent = msg;
  } else {
    el.textContent = msg;
  }
  el.className = `toast-msg explorer-toast show ${safeType}`;
  if (typeof el.showPopover === 'function') {
    try {
      if (!el.matches(':popover-open')) el.showPopover();
    } catch (_) {}
  }
  if (!el.dataset.toastBound) {
    el.dataset.toastBound = '1';
    const closeBtn = document.getElementById('toast-msg-close');
    if (closeBtn) {
      closeBtn.addEventListener('click', () => {
        const trigger = el._lastTrigger;
        hideToast();
        if (trigger && typeof trigger.focus === 'function' && document.contains(trigger)) {
          trigger.focus();
        }
      });
    }
    el.addEventListener('mouseleave', () => {
      if (el.classList.contains('show')) scheduleToastDismiss(1500);
    });
    el.addEventListener('focusout', (ev) => {
      if (el.classList.contains('show') && !el.contains(ev.relatedTarget)) {
        scheduleToastDismiss(1500);
      }
    });
  }
  el._lastTrigger = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  toastCurrentDuration = safeType === 'error' ? 5000 : 3500;
  scheduleToastDismiss(toastCurrentDuration);
}

function copyToClipboard(text, event) {
  if (event) {
    event.stopPropagation();
    event.preventDefault();
  }
  if (!text) return;
  if (navigator.clipboard && window.isSecureContext && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text).then(() => {
      showToast('Copied to clipboard: ' + text.slice(0, 16) + '...', 'info');
    }).catch(() => fallbackCopy(text));
  } else {
    fallbackCopy(text);
  }
}

function fallbackCopy(text) {
  const ta = document.createElement('textarea');
  ta.value = text;
  ta.style.position = 'fixed';
  ta.style.left = '-9999px';
  ta.style.opacity = '0';
  ta.setAttribute('readonly', '');
  document.body.appendChild(ta);
  try {
    ta.focus({ preventScroll: true });
    ta.select();
    ta.setSelectionRange(0, text.length);
    const ok = document.execCommand('copy');
    if (ok) {
      showToast('Copied to clipboard: ' + text.slice(0, 16) + '...', 'info');
      return true;
    }
    showToast('Clipboard copy failed — select and copy manually', 'error');
    return false;
  } catch (e) {
    console.error('Copy failed:', e);
    showToast('Clipboard copy failed — select and copy manually', 'error');
    return false;
  } finally {
    if (ta.parentNode) {
      document.body.removeChild(ta);
    }
  }
}

// --- TRU-EVOLVE Protocol Utilities ---
function isEvolveTx(data) {
  if (!data) return false;
  if (data.is_evolve || data.isEvolve) return true;
  const outputs = Array.isArray(data.outputs) ? data.outputs : [];
  return outputs.some(o => {
    const spk = (o.script_pubkey || '').toLowerCase();
    return spk.includes('5452555f45564f4c5645') || spk.includes('5452555f544f4b454e5f45564f4c5645');
  });
}

function parseEvolvePayload(spkHex) {
  if (!spkHex || typeof spkHex !== 'string') return null;
  const hex = spkHex.toLowerCase().replace(/^0x/, '');
  if (!hex.startsWith('6a')) return null;

  let idx = 2; // skip OP_RETURN (0x6a)
  const chunks = [];
  while (idx < hex.length) {
    const op = parseInt(hex.substr(idx, 2), 16);
    idx += 2;
    let len = 0;
    if (op <= 75) {
      len = op;
    } else if (op === 76) {
      len = parseInt(hex.substr(idx, 2), 16);
      idx += 2;
    } else {
      break;
    }
    if (idx + len * 2 > hex.length) break;
    const chunkHex = hex.substr(idx, len * 2);
    idx += len * 2;

    let str = '';
    let isAscii = true;
    for (let c = 0; c < chunkHex.length; c += 2) {
      const code = parseInt(chunkHex.substr(c, 2), 16);
      if (code >= 32 && code <= 126) {
        str += String.fromCharCode(code);
      } else {
        isAscii = false;
        break;
      }
    }
    chunks.push({ hex: chunkHex, str: isAscii ? str : null });
  }

  if (chunks.length > 0 && chunks[0].str && (chunks[0].str.includes('TRU_EVOLVE') || chunks[0].str.includes('TRU_TOKEN_EVOLVE'))) {
    return {
      protocol: chunks[0].str,
      tokenId: chunks[1] ? (chunks[1].str || chunks[1].hex) : '—',
      symbol: chunks[2] ? (chunks[2].str || 'NCFT') : 'NCFT',
      epoch: chunks[3] ? (chunks[3].str || '0') : '0',
      engine: chunks[4] ? (chunks[4].str || chunks[4].hex) : '—',
      mutation: chunks[5] ? (chunks[5].str || chunks[5].hex) : '—',
      prevHash: chunks[6] ? (chunks[6].str || chunks[6].hex) : '',
      newHash: chunks[7] ? (chunks[7].str || chunks[7].hex) : '',
    };
  }
  return null;
}

// --- Navigation & View Toggling ---

function showLiveFeedView(skipPushState) {
  const feedGrid = document.getElementById('explorer-feed-grid');
  const detailBox = document.getElementById('explorer-detail-box');
  if (feedGrid) feedGrid.style.display = 'grid';
  if (detailBox) {
    detailBox.style.display = 'none';
    detailBox.innerHTML = '';
  }
  if (!skipPushState && window.location.search) {
    window.history.pushState(null, '', '/explorer');
  }
}

function showDetailView() {
  const feedGrid = document.getElementById('explorer-feed-grid');
  const detailBox = document.getElementById('explorer-detail-box');
  if (feedGrid) feedGrid.style.display = 'none';
  if (detailBox) detailBox.style.display = 'flex';
}

async function inspectTx(txid, skipPushState) {
  const cleanTxid = String(txid || '').trim();
  if (!cleanTxid) return;

  const feedGrid = document.getElementById('explorer-feed-grid');
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  if (feedGrid) feedGrid.style.display = 'none';
  detailBox.style.display = 'flex';
  if (!skipPushState) {
    window.history.pushState(null, '', '/explorer?tx=' + encodeURIComponent(cleanTxid));
  }

  detailBox.innerHTML = `
    <div class="tru-tx-loading">
      <div class="tru-tx-spinner"></div>
      <p style="font-weight: 600; color: #cbd5e1;">Loading Transaction Details from TRU Node...</p>
      <code style="font-family: var(--font-mono); font-size: 0.8rem; color: #8c9ba5;">${escapeHtml(cleanTxid)}</code>
    </div>
  `;

  try {
    const res = await fetch(EXPLORER_BASE + '/api/tx/' + encodeURIComponent(cleanTxid));
    if (!res.ok) {
      const err = await res.json().catch(() => ({}));
      throw new Error(err.error || `HTTP ${res.status}`);
    }
    const data = await res.json();
    renderTxDetailContent(data);
  } catch (err) {
    detailBox.innerHTML = `
      <div class="detail-nav-row">
        <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
          ← Back to Live Feeds
        </button>
      </div>
      <div class="tru-tx-notice-box" style="margin-top: 14px;">
        <div style="font-size: 32px;"></div>
        <h4 style="color: #f43f5e; font-size: 1.1rem; margin: 0;">Transaction Not Found</h4>
        <p style="font-size: 0.85rem; color: #8c9ba5; margin: 0;">${escapeHtml(err.message)}</p>
        <button type="button" class="mecha-mini-btn" style="height: 28px; padding: 0 14px; margin-top: 8px;" data-inspect-tx="${escapeHtml(cleanTxid)}">Retry</button>
      </div>
    `;
  }
}

if (!window.__explorerClickDelegated) {
  window.__explorerClickDelegated = true;
  document.addEventListener('click', (e) => {
    const target = e.target;
    if (!target || typeof target.closest !== 'function') return;

    const actionEl = target.closest('[data-explorer-action]');
    if (actionEl) {
      e.preventDefault();
      const action = actionEl.dataset.explorerAction;
      if (action === 'live-feed') {
        showLiveFeedView();
      } else if (action === 'inspect-mempool') {
        inspectMempool();
      } else if (action === 'load-more-blocks' && typeof loadMoreBlocks === 'function') {
        loadMoreBlocks();
      } else if (action === 'load-more-txs' && typeof loadMoreTransactions === 'function') {
        loadMoreTransactions();
      } else if (action === 'load-more-addr-txs' && typeof loadMoreAddressTransactions === 'function') {
        loadMoreAddressTransactions();
      }
      return;
    }

    const copyEl = target.closest('[data-copy-text]');
    if (copyEl) {
      e.stopPropagation();
      e.preventDefault();
      copyToClipboard(copyEl.dataset.copyText, {
        target: copyEl,
        currentTarget: copyEl,
        stopPropagation: () => e.stopPropagation(),
        preventDefault: () => e.preventDefault(),
      });
      return;
    }

    const txEl = target.closest('[data-inspect-tx]');
    if (txEl) {
      e.preventDefault();
      inspectTx(txEl.dataset.inspectTx);
      return;
    }

    const blockEl = target.closest('[data-inspect-block]');
    if (blockEl) {
      e.preventDefault();
      inspectBlock(blockEl.dataset.inspectBlock);
      return;
    }

    const addrEl = target.closest('[data-inspect-address]');
    if (addrEl) {
      e.preventDefault();
      inspectAddress(addrEl.dataset.inspectAddress);
    }
  });
}

