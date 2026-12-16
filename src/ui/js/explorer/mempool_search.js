// --- Mempool Inspector & Global Search Handler ---

async function inspectMempool(preloadedData, skipPushState) {
  showDetailView();
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  if (!skipPushState) {
    window.history.pushState(null, '', '/explorer?view=mempool');
  }

  detailBox.innerHTML = `
    <div class="tru-tx-loading">
      <div class="tru-tx-spinner"></div>
      <p style="font-weight: 600; color: #cbd5e1;">Loading Mempool...</p>
    </div>
  `;

  try {
    let data = preloadedData;
    if (!data) {
      const res = await fetch(EXPLORER_BASE + '/api/mempool');
      if (!res.ok) throw new Error('HTTP ' + res.status);
      data = await res.json();
    }
    renderMempoolDetailContent(data);
  } catch (err) {
    detailBox.innerHTML = `
      <div class="detail-nav-row">
        <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
          ← Back to Live Feeds
        </button>
      </div>
      <div class="tru-tx-notice-box" style="margin-top: 14px;">
        <div style="font-size: 32px;"></div>
        <h4 style="color: #f43f5e; font-size: 1.1rem; margin: 0;">Failed to Load Mempool</h4>
        <p style="font-size: 0.85rem; color: #8c9ba5; margin: 0;">${escapeHtml(err.message)}</p>
        <button type="button" class="mecha-mini-btn" style="height: 28px; padding: 0 14px; margin-top: 8px;" data-explorer-action="inspect-mempool">Retry</button>
      </div>
    `;
  }
}

function renderMempoolDetailContent(data) {
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  const rawTxs = Array.isArray(data.transactions) ? data.transactions : (Array.isArray(data) ? data : []);
  const count = data.count !== undefined ? data.count : rawTxs.length;
  let totalTru = 0;
  for (const tx of rawTxs) {
    const isEv = isEvolveTx(tx);
    if (!isEv) {
      totalTru += tx.total_out_tru || (tx.total_out_atoms ? tx.total_out_atoms / 100000000 : 0);
    }
  }

  const txsListHtml = rawTxs.length > 0 ? rawTxs.map((tx, idx) => {
    const txid = tx.txid || '';
    const isEv = isEvolveTx(tx);
    const amount = isEv ? 0.0 : (tx.total_out_tru !== undefined ? tx.total_out_tru : (tx.total_out_atoms || 0) / 100000000);
    const timeText = tx.first_seen_sec ? timeAgo(tx.first_seen_sec) : 'Just now';
    const isHtlc = !!tx.is_htlc;
    const isVault = !!tx.is_vault_related;

    const feeStr = (tx.fee_tru !== undefined && tx.fee_tru !== null && !Number.isNaN(Number(tx.fee_tru)) ? Number(tx.fee_tru) : 0.0001).toFixed(4);

    return `
      <div class="feed-tx-item" data-inspect-tx="${escapeHtml(txid)}" style="cursor: pointer; padding: 12px 14px; ${isEv ? 'border-left: 3px solid #a855f7; background: linear-gradient(90deg, rgba(168, 85, 247, 0.06) 0%, rgba(15, 23, 42, 0.6) 100%);' : ''}">
        <div class="tx-item-left">
          <div class="tx-id-row" style="gap: 8px;">
            <span class="badge-confs" style="background: rgba(255, 184, 0, 0.15); color: #f59e0b; border-color: rgba(255, 184, 0, 0.4); font-size: 0.7rem; font-weight: 700;">PENDING</span>
            <span class="tx-id-text" style="font-size: 0.82rem;">${escapeHtml(txid.slice(0, 16))}...${escapeHtml(txid.slice(-10))}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(txid)}">Copy</button>
          </div>
          <div class="tx-badges-row" style="margin-top: 6px;">
            ${isHtlc ? '<span class="mini-tag-htlc" style="font-weight: 700;">HTLC SWAP</span>' : ''}
            ${isVault ? '<span class="mini-tag-vault" style="font-weight: 700;">VAULT</span>' : ''}
            <span style="font-size: 0.72rem; color: #94a3b8;">${tx.inputs_count || (tx.inputs ? tx.inputs.length : 1)} in / ${tx.outputs_count || (tx.outputs ? tx.outputs.length : 1)} out</span>
            <span style="font-size: 0.72rem; color: #64748b;">First seen: <span class="live-time-ago" data-timestamp="${tx.first_seen_sec || 0}">${timeText}</span></span>
          </div>
        </div>
        <div class="tx-item-right" style="text-align: right; align-items: flex-end;">
          ${isEv ? `
            <div style="display: flex; flex-direction: column; align-items: flex-end; gap: 4px;">
              <span class="badge-ai-evolve" style="background: linear-gradient(135deg, rgba(168, 85, 247, 0.22), rgba(192, 132, 252, 0.12)); color: #d8b4fe; border: 1px solid rgba(168, 85, 247, 0.45); font-size: 0.74rem; font-weight: 700; padding: 2px 8px; border-radius: 6px; box-shadow: 0 0 10px rgba(168, 85, 247, 0.15); display: inline-flex; align-items: center; gap: 4px;">
                EVOLVE
              </span>
              <span style="font-size: 0.72rem; color: #94a3b8; font-weight: 600; font-family: var(--font-mono);">Fee: ${feeStr} <span style="color: var(--tru-gold);">TRU</span></span>
            </div>
          ` : `
            <div class="tx-amount-val" style="font-size: 1rem; color: #38bdf8;">${amount.toFixed(4)} <span class="unit" style="font-size: 0.75rem;">TRU</span></div>
            <span style="font-size: 0.75rem; color: var(--accent-cyan); font-weight: 700;">Inspect Transaction ↗</span>
          `}
        </div>
      </div>
    `;
  }).join('') : `
    <div style="text-align: center; padding: 45px 20px; background: rgba(15, 23, 42, 0.4); border-radius: 12px; border: 1px dashed rgba(255, 255, 255, 0.08);">
      <svg width="36" height="36" viewBox="0 0 24 24" fill="none" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="22 12 18 12 15 21 9 3 6 12 2 12"></polyline></svg>
      <h4 style="color: #f8fafc; font-size: 1.1rem; margin: 0 0 8px 0; font-weight: 700;">Mempool is Empty</h4>
      <p style="color: #94a3b8; font-size: 0.85rem; max-width: 540px; margin: 0 auto; line-height: 1.5;">
        Currently there are no unconfirmed transactions awaiting mining.
      </p>
    </div>
  `;

  detailBox.innerHTML = `
    <!-- Nav Bar -->
    <div class="detail-nav-row" style="display: flex; justify-content: space-between; align-items: center;">
      <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
        ← Back to Live Feeds
      </button>
      <div style="display: flex; gap: 8px;">
        <button type="button" class="mecha-mini-btn" style="height: 30px; padding: 0 14px; font-weight: 700;" data-explorer-action="inspect-mempool">
          Refresh Mempool
        </button>
      </div>
    </div>

    <!-- Telemetry Cards -->
    <div class="explorer-stat-cards-grid" style="grid-template-columns: repeat(2, 1fr); margin-top: 14px; margin-bottom: 14px;">
      <div class="explorer-stat-card">
        <div class="stat-card-label">
          <span>Unconfirmed Transactions</span>
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="22 12 18 12 15 21 9 3 6 12 2 12"></polyline></svg>
        </div>
        <div class="stat-card-val" style="color: #f59e0b;">${count} TXs</div>
        <div class="stat-card-sub">Awaiting block inclusion</div>
      </div>

      <div class="explorer-stat-card">
        <div class="stat-card-label">
          <span>Total Pending Value</span>
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><path d="M16 8h-6a2 2 0 1 0 0 4h4a2 2 0 1 1 0 4H8"></path><line x1="12" y1="6" x2="12" y2="8"></line><line x1="12" y1="16" x2="12" y2="18"></line></svg>
        </div>
        <div class="stat-card-val" style="color: #38bdf8;">${totalTru.toFixed(4)} TRU</div>
        <div class="stat-card-sub">Aggregate transaction outputs</div>
      </div>
    </div>

    <!-- Transactions List Container -->
    <div class="tru-tx-meta-box">
      <div class="tru-tx-meta-title" style="display: flex; justify-content: space-between; align-items: center;">
        <span>Mempool Transactions (${count})</span>
        <span style="font-size: 0.75rem; color: #94a3b8; font-weight: 500;">Sorted by Arrival Time (Newest First)</span>
      </div>
      <div style="display: flex; flex-direction: column; gap: 8px; margin-top: 12px;">
        ${txsListHtml}
      </div>
    </div>
  `;
}

// --- Search Handler ---

async function handleExplorerSearch(event) {
  if (event) event.preventDefault();
  const input = document.getElementById('explorer-search-input');
  if (!input) return;
  const q = input.value.trim();
  if (!q) return;

  if (q.toLowerCase() === 'mempool') {
    inspectMempool();
    return;
  }

  if (/^\d+$/.test(q)) {
    inspectBlock(q);
    return;
  }

  showToast('Searching ledger for ' + q.slice(0, 16) + '...', 'info');

  try {
    const res = await fetch(EXPLORER_BASE + '/api/explorer/search?q=' + encodeURIComponent(q));
    const data = await res.json();
    const isFound = data && (data.found || (data.type && data.type !== 'not_found'));
    if (isFound) {
      const targetType = data.target_type || data.type;
      if (targetType === 'block') {
        const blk = data.block || data.data || {};
        inspectBlock(blk.height !== undefined ? blk.height : (blk.hash || q));
      } else if (targetType === 'tx') {
        const tx = data.tx || data.data || {};
        inspectTx(tx.txid || q);
      } else if (targetType === 'address') {
        const targetAddr = data.address || (data.data && data.data.address) || q;
        inspectAddress(targetAddr);
      } else if (targetType === 'mempool') {
        inspectMempool(data);
      }
    } else {
      showToast(data.error || 'No matching block, transaction, or address found.', 'error');
    }
  } catch (err) {
    showToast('Search query error: ' + err.message, 'error');
  }
}

