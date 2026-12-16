// --- Block Inspector & Renderer ---

async function inspectBlock(query, skipPushState) {
  const cleanQ = String(query || '').trim();
  if (!cleanQ) return;

  const feedGrid = document.getElementById('explorer-feed-grid');
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  if (feedGrid) feedGrid.style.display = 'none';
  detailBox.style.display = 'flex';
  if (!skipPushState) {
    window.history.pushState(null, '', '/explorer?block=' + encodeURIComponent(cleanQ));
  }

  detailBox.innerHTML = `
    <div class="tru-tx-loading">
      <div class="tru-tx-spinner"></div>
      <p style="font-weight: 600; color: #cbd5e1;">Loading Block Telemetry from TRU Node...</p>
      <code style="font-family: var(--font-mono); font-size: 0.8rem; color: #8c9ba5;">${escapeHtml(cleanQ)}</code>
    </div>
  `;

  try {
    const res = await fetch(EXPLORER_BASE + '/api/block/' + encodeURIComponent(cleanQ));
    if (!res.ok) {
      const err = await res.json().catch(() => ({}));
      throw new Error(err.error || `HTTP ${res.status}`);
    }
    const data = await res.json();
    renderBlockDetailContent(data.block);
  } catch (err) {
    detailBox.innerHTML = `
      <div class="detail-nav-row">
        <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
          ← Back to Live Feeds
        </button>
      </div>
      <div class="tru-tx-notice-box" style="margin-top: 14px;">
        <div style="font-size: 32px;"></div>
        <h4 style="color: #f43f5e; font-size: 1.1rem; margin: 0;">Block Not Found</h4>
        <p style="font-size: 0.85rem; color: #8c9ba5; margin: 0;">${escapeHtml(err.message)}</p>
        <button type="button" class="mecha-mini-btn" style="height: 28px; padding: 0 14px; margin-top: 8px;" data-inspect-block="${escapeHtml(cleanQ)}">Retry</button>
      </div>
    `;
  }
}

function renderBlockDetailContent(b) {
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox || !b) return;

  const prevHeight = b.height > 0 ? b.height - 1 : null;
  const nextHeight = b.height < currentTipHeight ? b.height + 1 : null;

  const txsHtml = Array.isArray(b.txids) && b.txids.length > 0 ? b.txids.map((txid, idx) => `
    <div class="feed-tx-item" data-inspect-tx="${escapeHtml(txid)}">
      <div class="tx-item-left" style="max-width: 100%;">
        <div class="tx-id-row">
          <span style="color: var(--text-dim); font-size: 0.74rem; font-family: var(--font-mono);">#${idx + 1}</span>
          <span class="tx-id-text">${escapeHtml(txid)}</span>
          <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(txid)}">Copy</button>
        </div>
      </div>
    </div>
  `).join('') : `<div style="color: #64748b; padding: 12px; text-align: center;">No transactions found in this block.</div>`;

  detailBox.innerHTML = `
    <div class="detail-nav-row">
      <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
        ← Back to Live Feeds
      </button>
      <div style="display: flex; gap: 8px;">
        ${prevHeight !== null ? `
          <button type="button" class="detail-back-btn" data-inspect-block="${prevHeight}">
            ← Prev #${prevHeight}
          </button>
        ` : ''}
        ${nextHeight !== null ? `
          <button type="button" class="detail-back-btn" data-inspect-block="${nextHeight}">
            Next #${nextHeight} →
          </button>
        ` : ''}
      </div>
    </div>

    <!-- Block Header Card -->
    <div class="tru-tx-banner-box">
      <div style="display: flex; justify-content: space-between; align-items: center;">
        <span class="tru-tx-banner-label">Block #${b.height} Hash</span>
        <button type="button" class="mecha-mini-btn" data-copy-text="${escapeHtml(b.hash)}">
          Copy Hash
        </button>
      </div>
      <div class="tru-tx-hash-row">
        <span class="tru-tx-hash-val" style="color: var(--tru-gold);">${escapeHtml(b.hash)}</span>
      </div>
      <div class="tru-tx-badges-row">
        <span class="badge-confs">● VERIFIED BLOCK</span>
        <span class="take-modal-pill-badge" style="color: var(--accent-cyan);">
          ${b.tx_count} ${b.tx_count === 1 ? 'Transaction' : 'Transactions'}
        </span>
        <span class="take-modal-pill-badge" style="color: #cbd5e1;">
          ${(b.total_amount_tru || 0).toFixed(4)} TRU Output
        </span>
      </div>
    </div>

    <!-- Metadata Grid -->
    <div class="tru-tx-meta-box">
      <div class="tru-tx-meta-title">Block Header Data & Proof of Work</div>
      <div class="tru-tx-meta-grid">
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Block Height:</span>
          <span class="tru-tx-meta-val highlight-gold">#${b.height}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Transactions Count:</span>
          <span class="tru-tx-meta-val">${b.tx_count}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Nonce:</span>
          <span class="tru-tx-meta-val">${b.nonce}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Target Bits:</span>
          <span class="tru-tx-meta-val">0x${(b.bits || 0).toString(16)}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Block Size:</span>
          <span class="tru-tx-meta-val">${b.size_bytes} bytes</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Version:</span>
          <span class="tru-tx-meta-val">${b.version}</span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Previous Block Hash:</span>
          <span class="tru-tx-meta-val">
            ${b.prev_hash ? `
              <button type="button" data-inspect-block="${escapeHtml(b.prev_hash)}" style="background: none; border: none; padding: 0; font: inherit; color: #60a5fa; text-decoration: underline; cursor: pointer;">${escapeHtml(b.prev_hash)}</button>
            ` : 'Genesis'}
          </span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Merkle Root:</span>
          <span class="tru-tx-meta-val" title="${escapeHtml(b.merkle_root)}">${escapeHtml(b.merkle_root)}</span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Timestamp:</span>
          <span class="tru-tx-meta-val">${escapeHtml(b.formatted_time || 'Recent')}${b.timestamp ? ` <span style="white-space: nowrap; color: #94a3b8; font-size: 0.74rem;">(<span class="live-time-ago" data-timestamp="${b.timestamp}">${timeAgo(b.timestamp)}</span>)</span>` : ''}</span>
        </div>
      </div>
    </div>

    <!-- Included Transactions List -->
    <div class="tru-tx-meta-box">
      <div class="tru-tx-meta-title" style="display: flex; justify-content: space-between; align-items: center;">
        <span>Included Transactions (${b.tx_count})</span>
      </div>
      <div style="display: flex; flex-direction: column; gap: 8px; margin-top: 10px;">
        ${txsHtml}
      </div>
    </div>
  `;
}

