async function copyTxToClipboard(text, event) {
  if (event) {
    event.stopPropagation();
    event.preventDefault();
  }
  if (!text) return;
  const rawCurrent = (event && event.currentTarget && event.currentTarget !== document) ? event.currentTarget : null;
  const target = event
    ? ((event.target && typeof event.target.closest === 'function' && event.target.closest('button')) || rawCurrent || event.target)
    : null;
  const originalHtml = target
    ? (target.dataset.origHtml || (target.dataset.origHtml = target.innerHTML))
    : '';

  const showSuccess = () => {
    if (target) {
      if (target._copyTimer) {
        clearTimeout(target._copyTimer);
      }
      target.innerHTML = '✓ Copied!';
      target.style.color = '#10b981';
      target._copyTimer = setTimeout(() => {
        target.innerHTML = target.dataset.origHtml || originalHtml;
        target.style.color = '';
        target._copyTimer = null;
      }, 1500);
    }
  };

  const isAndroidApk = navigator.userAgent.includes('TRUSWAP_APK');
  const isAndroid = isAndroidApk || /Android/i.test(navigator.userAgent);

  if (isAndroidApk && typeof sendSocketAction === 'function') {
    try {
      await sendSocketAction('set_clipboard', { text });
      showSuccess();
      return;
    } catch (e) {
      console.warn('Android native set_clipboard failed, falling back:', e);
    }
  }

  if (navigator.clipboard && window.isSecureContext && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      showSuccess();
      return;
    } catch (e) {
      console.warn('Clipboard API failed, falling back:', e);
    }
  }

  if (fallbackCopy(text)) {
    showSuccess();
    return;
  }

  if (typeof showMiniPrompt === 'function') {
    const promptMsg = isAndroid
      ? 'Tap and hold text below to copy manually:'
      : 'Copy to clipboard: Ctrl+C, Enter';
    showMiniPrompt(promptMsg, text, 'Copy to Clipboard', '');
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
    return document.execCommand('copy');
  } catch (e) {
    console.error('Copy failed:', e);
    return false;
  } finally {
    if (ta.parentNode) {
      document.body.removeChild(ta);
    }
  }
}

function escapeHtml(str) {
  if (str === null || str === undefined) return '';
  return String(str)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#039;');
}
window.escapeHtml = escapeHtml;
window.copyTxToClipboard = copyTxToClipboard;

function openExplorerTarget(targetUrl, event) {
  if (event) {
    if (typeof event.stopPropagation === 'function') event.stopPropagation();
    if (typeof event.preventDefault === 'function') event.preventDefault();
  }
  const win = window.open(targetUrl, '_blank', 'noopener,noreferrer');
  if (!win) {
    window.location.href = targetUrl;
  }
}

let _truTxModalInvoker = null;
let _truTxRefreshTimer = null;
let _activeTruTxModalTxid = '';

function stopTruTxRefreshTimer() {
  if (_truTxRefreshTimer) {
    clearInterval(_truTxRefreshTimer);
    _truTxRefreshTimer = null;
  }
}

async function openTruTxModal(txid, event) {
  if (event) {
    if (typeof event.stopPropagation === 'function') event.stopPropagation();
    if (typeof event.preventDefault === 'function') event.preventDefault();
  }
  const cleanTxid = String(txid || '').trim();
  if (!cleanTxid) return;

  const modal = document.getElementById('tru-tx-modal');
  const body = document.getElementById('tru-tx-modal-body');
  if (!modal || !body) {
    openExplorerTarget('/explorer?tx=' + encodeURIComponent(cleanTxid), event);
    return;
  }

  _truTxModalInvoker = (event && event.currentTarget && event.currentTarget !== document)
    ? event.currentTarget
    : document.activeElement;
  _activeTruTxModalTxid = cleanTxid;
  stopTruTxRefreshTimer();

  modal.style.display = 'flex';
  modal.classList.add('open');
  modal.setAttribute('aria-hidden', 'false');
  document.body.classList.add('modal-open');

  body.textContent = '';
  const loadingDiv = document.createElement('div');
  loadingDiv.style.cssText = 'padding: 24px; text-align: center; color: #94a3b8; font-size: 0.85rem;';
  loadingDiv.textContent = `Loading TRU transaction ${cleanTxid.slice(0, 12)}...`;
  body.appendChild(loadingDiv);

  try {
    const resp = await fetch('/api/tx/' + encodeURIComponent(cleanTxid));
    const data = await resp.json();
    if (!resp.ok || !data || data.found === false) {
      throw new Error((data && data.error) || 'Transaction not found on TRU node');
    }
    if (_activeTruTxModalTxid !== cleanTxid || !modal.classList.contains('open')) return;
    renderTruTxModalContent(data);
    if (!data.is_confirmed || Number(data.confirmations || 0) < 6) {
      _truTxRefreshTimer = setInterval(async () => {
        if (!modal.classList.contains('open') || _activeTruTxModalTxid !== cleanTxid) {
          stopTruTxRefreshTimer();
          return;
        }
        try {
          const r = await fetch('/api/tx/' + encodeURIComponent(cleanTxid));
          const latest = await r.json();
          if (r.ok && latest && latest.found !== false && modal.classList.contains('open') && _activeTruTxModalTxid === cleanTxid) {
            renderTruTxModalContent(latest);
            if (latest.is_confirmed && Number(latest.confirmations || 0) >= 6) {
              stopTruTxRefreshTimer();
            }
          }
        } catch (e) {}
      }, 10000);
    }
  } catch (err) {
    body.textContent = '';
    const errBox = document.createElement('div');
    errBox.style.cssText = 'padding: 18px; border-radius: 10px; background: rgba(239, 68, 68, 0.1); border: 1px solid rgba(239, 68, 68, 0.3); color: #f87171; font-size: 0.82rem; display: flex; flex-direction: column; gap: 10px;';
    const msgEl = document.createElement('div');
    msgEl.textContent = `Unable to load transaction inline: ${err && err.message ? err.message : 'Lookup failed'}`;
    const btnRow = document.createElement('div');
    btnRow.style.cssText = 'display: flex; gap: 8px; flex-wrap: wrap;';
    const fullBtn = document.createElement('button');
    fullBtn.type = 'button';
    fullBtn.className = 'mecha-mini-btn';
    fullBtn.textContent = 'Open Full Explorer';
    fullBtn.dataset.openExplorerUrl = '/explorer?tx=' + encodeURIComponent(cleanTxid);
    const copyBtn = document.createElement('button');
    copyBtn.type = 'button';
    copyBtn.className = 'mecha-mini-btn';
    copyBtn.textContent = 'Copy TXID';
    copyBtn.dataset.copyTx = cleanTxid;
    btnRow.appendChild(fullBtn);
    btnRow.appendChild(copyBtn);
    errBox.appendChild(msgEl);
    errBox.appendChild(btnRow);
    body.appendChild(errBox);
  }
}

function openBlockModal(height, event) {
  const numHeight = Number(height);
  if (!Number.isFinite(numHeight) || numHeight < 0) return;
  openExplorerTarget('/explorer?block=' + encodeURIComponent(String(Math.floor(numHeight))), event);
}

function closeTruTxModal() {
  stopTruTxRefreshTimer();
  _activeTruTxModalTxid = '';
  const modal = document.getElementById('tru-tx-modal');
  if (!modal) return;
  if (document.activeElement && modal.contains(document.activeElement) && typeof document.activeElement.blur === 'function') {
    document.activeElement.blur();
  }
  modal.classList.remove('open');
  modal.style.display = 'none';
  modal.setAttribute('aria-hidden', 'true');
  document.body.classList.remove('modal-open');
  const invoker = _truTxModalInvoker;
  _truTxModalInvoker = null;
  if (invoker && typeof invoker.focus === 'function' && document.contains(invoker)) {
    try { invoker.focus(); } catch (e) {}
  }
}

function renderTruTxModalContent(data) {
  const body = document.getElementById('tru-tx-modal-body');
  if (!body) return;

  const isConfirmed = !!data.is_confirmed;
  const confs = data.confirmations !== undefined ? data.confirmations : (isConfirmed ? 1 : 0);
  const blockHeight = data.block_height !== null && data.block_height !== undefined ? data.block_height : 'Mempool Pending';
  const blockHash = data.block_hash || '—';
  const shortBlockHash = blockHash.length > 28 ? `${blockHash.slice(0, 14)}...${blockHash.slice(-10)}` : blockHash;

  const inputs = Array.isArray(data.inputs) ? data.inputs : [];
  const outputs = Array.isArray(data.outputs) ? data.outputs : [];

  const inputsHtml = inputs.length > 0 ? inputs.map((inp, idx) => {
    const isCb = inp.is_coinbase || (inp.prev_txid && (inp.prev_txid.toLowerCase().includes('genesis') || inp.prev_txid.split('').every(c => c === '0')));
    const prevTx = inp.prev_txid || '0000000000000000000000000000000000000000000000000000000000000000';
    const shortPrev = prevTx.length > 20 ? `${prevTx.slice(0, 9)}...${prevTx.slice(-7)}` : prevTx;
    return `
      <div class="tru-tx-io-item">
        <div class="tru-tx-target-group">
          ${isCb ? `<span style="color: #fbbf24; font-weight: 700;"> Coinbase</span>` : `
            <span class="tru-tx-target-link" data-open-tru-tx="${escapeHtml(prevTx)}" title="Inspect Prevout: ${escapeHtml(prevTx)}">${escapeHtml(shortPrev)}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 6px; font-size: 0.65rem;" data-copy-tx="${escapeHtml(prevTx)}" title="Copy Prevout TXID"><svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="display:inline-block; vertical-align:middle; margin-right:2px;"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>Copy</button>
          `}
        </div>
        <div style="color: #8c9ba5; font-size: 0.74rem; font-weight: 600;">
          ${isCb ? 'Newly Minted' : `Output #${inp.prev_vout !== undefined ? inp.prev_vout : idx}`}
        </div>
      </div>
    `;
  }).join('') : `
    <div class="tru-tx-io-item" style="justify-content: center; color: #64748b;">
      No inputs recorded
    </div>
  `;

  const outputsHtml = outputs.length > 0 ? outputs.map(out => {
    const target = out.display_target || out.address || `${data.txid}:${out.vout}`;
    const shortTarget = target.length > 20 ? `${target.slice(0, 10)}...${target.slice(-6)}` : target;
    const amt = typeof out.amount_tru === 'number' ? out.amount_tru : parseFloat(out.amount_tru || 0);
    const amtStr = amt.toFixed(amt > 0 && amt < 0.0001 ? 8 : (amt % 1 === 0 ? 0 : 7));

    return `
      <div class="tru-tx-io-item">
        <div class="tru-tx-target-group">
          <span class="tru-tx-target-text" title="${escapeHtml(target)}">${escapeHtml(shortTarget)}</span>
          ${out.address ? `<button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 6px; font-size: 0.65rem;" data-copy-tx="${escapeHtml(out.address)}" title="Copy Address"><svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="display:inline-block; vertical-align:middle; margin-right:2px;"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>Copy</button>` : ''}
          ${out.is_htlc ? '<span class="mini-tag-htlc">HTLC</span>' : ''}
          ${out.is_vault ? '<span class="mini-tag-vault">Vault</span>' : ''}
        </div>
        <div class="tru-tx-io-amount">
          ${amtStr}<span class="tru-unit">TRU</span>
        </div>
      </div>
    `;
  }).join('') : `
    <div class="tru-tx-io-item" style="justify-content: center; color: #64748b;">
      No outputs
    </div>
  `;

  body.innerHTML = `
    <!-- Top Banner Card -->
    <div class="tru-tx-banner-box">
      <div style="display: flex; justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap;">
        <span class="tru-tx-banner-label">Transaction Hash (TRU P2P)</span>
        <div style="display: flex; align-items: center; gap: 6px;">
          <button type="button" class="mecha-mini-btn" data-open-explorer-url="${escapeHtml('/explorer?tx=' + encodeURIComponent(data.txid || ''))}" title="Open Full TRU Explorer">
            Open Full Explorer
          </button>
          <button type="button" class="mecha-mini-btn" data-copy-tx="${escapeHtml(data.txid)}" title="Copy Full TXID">
            Copy TXID
          </button>
        </div>
      </div>
      <div class="tru-tx-hash-row">
        <span class="tru-tx-hash-val" id="tru-modal-txid" title="${escapeHtml(data.txid)}">${escapeHtml(data.txid)}</span>
      </div>
      <div class="tru-tx-badges-row">
        <span class="badge-confs" style="${isConfirmed ? '' : 'background: rgba(255, 184, 0, 0.12); color: var(--tru-gold); border-color: rgba(255, 184, 0, 0.3);'}">
          ${isConfirmed ? '● CONFIRMED' : ' MEMPOOL'}
        </span>
        <span class="take-modal-pill-badge" style="color: #60a5fa; font-weight: 600;">
           ${confs} ${confs === 1 ? 'Confirmation' : 'Confirmations'}
        </span>
        ${data.block_height !== null && data.block_height !== undefined ? `
          <span class="take-modal-pill-badge" style="color: var(--tru-gold); font-weight: 600;">
            Block #${data.block_height}
          </span>
        ` : ''}
      </div>
    </div>

    <!-- Inputs & Outputs -->
    <div class="tru-tx-io-grid">
      <div class="tru-tx-io-col">
        <div class="tru-tx-io-title inputs">
          <span>↓ Inputs</span>
        </div>
        <div class="tru-tx-io-list">
          ${inputsHtml}
        </div>
      </div>
      <div class="tru-tx-io-col">
        <div class="tru-tx-io-title outputs">
          <span>↑ Outputs</span>
        </div>
        <div class="tru-tx-io-list">
          ${outputsHtml}
        </div>
      </div>
    </div>

    <!-- Metadata Grid -->
    <div class="tru-tx-meta-box">
      <div class="tru-tx-meta-title">Metadata & Telemetry</div>
      <div class="tru-tx-meta-grid">
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Block Height:</span>
          <span class="tru-tx-meta-val highlight-gold">${blockHeight}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Confirmations:</span>
          <span class="tru-tx-meta-val">${confs} ${confs === 1 ? 'Confirmation' : 'Confirmations'}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Lock Time:</span>
          <span class="tru-tx-meta-val">${data.lock_time || 0}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Version:</span>
          <span class="tru-tx-meta-val">${data.version || 1}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Is Coinbase:</span>
          <span class="tru-tx-meta-val">${data.is_coinbase ? 'Yes' : 'No'}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Block Hash:</span>
          <span class="tru-tx-meta-val" title="${escapeHtml(blockHash)}">
            ${escapeHtml(shortBlockHash)}
            ${blockHash && blockHash !== '—' ? `<button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 6px; font-size: 0.65rem; margin-left: 4px;" data-copy-tx="${escapeHtml(blockHash)}" title="Copy Block Hash"><svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="display:inline-block; vertical-align:middle; margin-right:2px;"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>Copy</button>` : ''}
          </span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Timestamp:</span>
          <span class="tru-tx-meta-val">${escapeHtml(data.formatted_time || 'Recent')}</span>
        </div>
      </div>
    </div>
  `;
}

window.openTruTxModal = openTruTxModal;
window.openBlockModal = openBlockModal;
window.closeTruTxModal = closeTruTxModal;

if (!window.__truTxModalClickDelegated) {
  window.__truTxModalClickDelegated = true;
  document.addEventListener('click', (e) => {
    const target = e.target;
    if (!target || typeof target.closest !== 'function') return;

    const copyEl = target.closest('[data-copy-tx]');
    if (copyEl) {
      copyTxToClipboard(copyEl.dataset.copyTx, {
        target: copyEl,
        currentTarget: copyEl,
        stopPropagation: () => e.stopPropagation(),
        preventDefault: () => e.preventDefault(),
      });
      return;
    }

    const openEl = target.closest('[data-open-tru-tx]');
    if (openEl) {
      openTruTxModal(openEl.dataset.openTruTx, e);
      return;
    }

    const explorerEl = target.closest('[data-open-explorer-url]');
    if (explorerEl && explorerEl.dataset.openExplorerUrl) {
      openExplorerTarget(explorerEl.dataset.openExplorerUrl, e);
    }
  });
}

