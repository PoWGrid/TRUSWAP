// --- Address Inspector & Ledger Pagination ---

let currentAddressTxsLimit = 30;
let currentAddressData = null;

function extractAddressPayload(data) {
  if (!data || typeof data !== 'object') {
    return { payload: {}, addr: '', txs: [] };
  }
  const payload = data.data || data;
  const addr = payload.address || data.address || '';
  const txs = Array.isArray(payload.txs)
    ? payload.txs
    : (Array.isArray(payload.txids)
        ? payload.txids
        : (Array.isArray(data.txs)
            ? data.txs
            : (Array.isArray(data.txids) ? data.txids : [])));
  return { payload, addr, txs };
}

function loadMoreAddressTransactions() {
  currentAddressTxsLimit += 30;
  if (currentAddressData) {
    const { addr, txs } = extractAddressPayload(currentAddressData);
    renderAddressTransactionsList(txs, addr);
  }
}
window.loadMoreAddressTransactions = loadMoreAddressTransactions;

function renderAddressTransactionsList(txs, addr) {
  const container = document.getElementById('address-txs-list');
  const titleEl = document.getElementById('address-txs-title');
  if (!container) return;

  const total = txs.length;
  const displayed = txs.slice(0, currentAddressTxsLimit);

  if (titleEl) {
    if (total > displayed.length) {
      titleEl.textContent = `Observed Transactions (${displayed.length} of ${total})`;
    } else {
      titleEl.textContent = `Observed Transactions (${total})`;
    }
  }

  if (total === 0) {
    container.innerHTML = `<div style="color: #64748b; padding: 20px; text-align: center;">No transactions found on-chain for this address.</div>`;
    return;
  }

  const itemsHtml = displayed.map((item, idx) => {
    const tx = typeof item === 'string' ? { txid: item } : (item || {});
    const txid = tx.txid || (typeof item === 'string' ? item : '');
    let receivedAtoms = 0;
    if (Array.isArray(tx.outputs)) {
      for (const out of tx.outputs) {
        if (out.address === addr) {
          receivedAtoms += out.amount_atoms || 0;
        }
      }
    }
    const receivedTru = receivedAtoms / 100000000;
    const flowBadge = receivedAtoms > 0
      ? `<span class="badge-confs" style="background: rgba(0, 255, 102, 0.12); color: #00ff66; border-color: rgba(0, 255, 102, 0.35); font-weight: 700;">+${receivedTru.toFixed(4)} TRU</span>`
      : '';

    return `
      <div class="feed-tx-item" data-inspect-tx="${escapeHtml(txid)}">
        <div class="tx-item-left">
          <div class="tx-id-row">
            <span style="color: var(--text-dim); font-size: 0.74rem;">#${idx + 1}</span>
            <span class="tx-id-text">${escapeHtml(txid)}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(txid)}">Copy</button>
          </div>
          <div class="tx-badges-row">
            <span class="badge-confs">${tx.block_height ? `Block #${tx.block_height}` : 'Confirmed'}</span>
            ${flowBadge}
            ${tx.timestamp ? `<span style="font-size: 0.7rem; color: #8c9ba5;" class="live-time-ago" data-timestamp="${tx.timestamp}">${timeAgo(tx.timestamp)}</span>` : ''}
          </div>
        </div>
        <div class="tx-item-right">
          <span class="block-txs-badge" style="cursor: pointer;">Inspect ↗</span>
        </div>
      </div>
    `;
  }).join('');

  let loadMoreHtml = '';
  if (total > currentAddressTxsLimit) {
    loadMoreHtml = `
      <div style="text-align: center; padding: 12px 0 4px 0;">
        <button type="button" class="mecha-mini-btn" style="height: 36px; padding: 0 20px; font-size: 0.82rem; font-weight: 700; width: 100%; justify-content: center;" data-explorer-action="load-more-addr-txs">
          Load More Transactions (+30)
        </button>
      </div>
    `;
  } else if (total > 30) {
    loadMoreHtml = `
      <div style="text-align: center; color: var(--text-dim); padding: 12px 0 4px 0; font-size: 0.76rem; font-family: var(--font-mono);">
        ✓ All ${total} transactions displayed
      </div>
    `;
  }

  container.innerHTML = itemsHtml + loadMoreHtml;
}

async function inspectAddress(addr, skipPushState) {
  const cleanA = String(addr || '').trim();
  if (!cleanA) return;

  currentAddressTxsLimit = 30;
  currentAddressData = null;

  const feedGrid = document.getElementById('explorer-feed-grid');
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  if (feedGrid) feedGrid.style.display = 'none';
  detailBox.style.display = 'flex';
  if (!skipPushState) {
    window.history.pushState(null, '', '/explorer?address=' + encodeURIComponent(cleanA));
  }

  detailBox.innerHTML = `
    <div class="tru-tx-loading">
      <div class="tru-tx-spinner"></div>
      <p style="font-weight: 600; color: #cbd5e1;">Querying Address History from TRU Ledger...</p>
      <code style="font-family: var(--font-mono); font-size: 0.8rem; color: #8c9ba5;">${escapeHtml(cleanA)}</code>
    </div>
  `;

  try {
    const res = await fetch(EXPLORER_BASE + '/api/explorer/search?q=' + encodeURIComponent(cleanA));
    const data = await res.json();
    const isFound = data && (data.found || data.type === 'address' || data.target_type === 'address');
    if (!isFound) {
      throw new Error(data.error || 'Address not observed in current scanned block window.');
    }
    renderAddressDetailContent(data);
  } catch (err) {
    detailBox.innerHTML = `
      <div class="detail-nav-row">
        <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
          ← Back to Live Feeds
        </button>
      </div>
      <div class="tru-tx-notice-box" style="margin-top: 14px;">
        <svg width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><line x1="12" y1="16" x2="12" y2="12"></line><line x1="12" y1="8" x2="12.01" y2="8"></line></svg>
        <h4 style="color: #38bdf8; font-size: 1.1rem; margin: 0;">Address Notice</h4>
        <p style="font-size: 0.85rem; color: #8c9ba5; margin: 0;">${escapeHtml(err.message)}</p>
        <button type="button" class="mecha-mini-btn" style="height: 28px; padding: 0 14px; margin-top: 8px;" data-inspect-address="${escapeHtml(cleanA)}">Refresh</button>
      </div>
    `;
  }
}

function renderAddressDetailContent(data) {
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  currentAddressData = data;
  const { payload, addr, txs } = extractAddressPayload(data);
  const balanceTru = payload.balance_tru !== undefined ? payload.balance_tru : (data.balance_tru || 0);
  const utxoCount = payload.utxo_count !== undefined ? payload.utxo_count : (data.utxo_count || (payload.utxos ? payload.utxos.length : 0));
  const totalReceived = payload.total_received_tru !== undefined ? payload.total_received_tru : (data.total_received_tru || balanceTru);
  const totalSent = payload.total_sent_tru !== undefined ? payload.total_sent_tru : (data.total_sent_tru || 0);

  detailBox.innerHTML = `
    <div class="detail-nav-row">
      <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
        ← Back to Live Feeds
      </button>
    </div>

    <!-- Address Card -->
    <div class="tru-tx-banner-box">
      <div style="display: flex; justify-content: space-between; align-items: center;">
        <span class="tru-tx-banner-label">TRU Wallet Address</span>
        <button type="button" class="mecha-mini-btn" data-copy-text="${escapeHtml(addr)}">
          Copy Address
        </button>
      </div>
      <div class="tru-tx-hash-row">
        <span class="tru-tx-hash-val" style="color: var(--accent-cyan); font-size: clamp(0.74rem, 3.6vw, 0.98rem); letter-spacing: -0.2px;">${escapeHtml(addr)}</span>
      </div>
      <div class="tru-tx-badges-row">
        <span class="badge-confs">● ACTIVE</span>
        <span class="badge-confs" style="background: rgba(0, 240, 255, 0.15); color: #00f0ff; border-color: rgba(0, 240, 255, 0.4); font-size: 0.72rem; font-weight: 800;">
          ${balanceTru.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 4 })} TRU
        </span>
        <span class="take-modal-pill-badge" style="color: var(--tru-gold); font-size: 0.70rem;">
          ${txs.length} TXs
        </span>
      </div>
    </div>

    <!-- Financial Telemetry Grid -->
    <div class="address-stats-grid">
      <div class="explorer-stat-card address-stat-hero">
        <div class="stat-card-label">
          <span style="color: var(--accent-cyan); font-weight: 700;">Confirmed Balance</span>
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><path d="M16 8h-6a2 2 0 1 0 0 4h4a2 2 0 1 1 0 4H8"></path><line x1="12" y1="6" x2="12" y2="8"></line><line x1="12" y1="16" x2="12" y2="18"></line></svg>
        </div>
        <div class="stat-card-val hero-val" style="color: #00f0ff;">
          ${balanceTru.toLocaleString('en-US', { minimumFractionDigits: 4, maximumFractionDigits: 8 })} <span class="stat-unit">TRU</span>
        </div>
        <div class="stat-card-sub" style="color: #94a3b8;">
          ${utxoCount.toLocaleString()} Unspent UTXO outputs
        </div>
      </div>

      <div class="explorer-stat-card">
        <div class="stat-card-label">
          <span>Total Received</span>
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg>
        </div>
        <div class="stat-card-val" style="color: var(--accent-green); font-size: clamp(0.92rem, 3.6vw, 1.25rem);">
          +${totalReceived.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} <span class="stat-unit">TRU</span>
        </div>
        <div class="stat-card-sub">Cumulative inflow</div>
      </div>

      <div class="explorer-stat-card">
        <div class="stat-card-label">
          <span>Total Sent / Spent</span>
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="17 8 12 3 7 8"></polyline><line x1="12" y1="3" x2="12" y2="15"></line></svg>
        </div>
        <div class="stat-card-val" style="color: #f43f5e; font-size: clamp(0.92rem, 3.6vw, 1.25rem);">
          -${totalSent.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} <span class="stat-unit">TRU</span>
        </div>
        <div class="stat-card-sub">Cumulative outflow</div>
      </div>
    </div>

    <!-- Transactions List -->
    <div class="tru-tx-meta-box" style="margin-top: 4px;">
      <div class="tru-tx-meta-title" id="address-txs-title">Observed Transactions</div>
      <div id="address-txs-list" style="display: flex; flex-direction: column; gap: 8px; margin-top: 10px;">
        <!-- Injected via renderAddressTransactionsList -->
      </div>
    </div>
  `;

  renderAddressTransactionsList(txs, addr);
}

