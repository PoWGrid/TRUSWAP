function loadMoreHistory() {
  currentHistoryLimit += 30;
  renderTradeHistory();
}
window.loadMoreHistory = loadMoreHistory;

async function renderTradeHistory() {
  const historyContainer = document.getElementById('trade-history-container');
  const tableContainer = document.querySelector('.table-container.orderbook-frame');

  const trackerEl = document.getElementById('active-swaps-tracker');

  if (currentFilter === 'history' || currentFilter === 'ledger') {
    if (tableContainer) tableContainer.style.display = 'none';
    if (trackerEl) trackerEl.style.display = 'none';
    if (historyContainer) historyContainer.style.display = 'flex';
  }

  if (!historyContainer) return;

  if (!historicalLedgerData && ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify({ action: "req_swaps_ledger" }));
  }

  const swaps = (historicalLedgerData && historicalLedgerData.swaps) ? historicalLedgerData.swaps : [];

  if (swaps.length === 0) {
    historyContainer.innerHTML = `
      <div class="hist-empty-card">
        <div class="hist-empty-icon"><svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><polyline points="12 6 12 12 16 14"></polyline></svg></div>
        <div class="hist-empty-title">No Historical Swaps</div>
        <div class="hist-empty-desc">No atomic swaps found in scanned blocks yet. Completed trades and on-chain HTLC locks will appear here in real time.</div>
      </div>
    `;
    return;
  }

  const settledHashes = new Set();
  for (const s of swaps) {
    const cleanH = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
    const hasTargetLock = typeof hasCounterchainLock === 'function'
      ? hasCounterchainLock(s)
      : Boolean(s.base_lock_tx || s.base_claimed);
    if (s.status === 'Claimed' || s.status === 'Refunded' || s.is_spent || s.spent_by_txid || s.base_claimed || s.vault_status === 1 || (s.status === 'Expired' && !s.txid && !hasTargetLock && (!s.vault_step || s.vault_step < 2))) {
      settledHashes.add(cleanH);
    }
  }

  const activeSwaps = swaps.filter(s => (s.status === 'Active' || s.status === 'ExpiringSoon') && !s.is_spent && !s.base_claimed && (s.vault_status === 0 || s.vault_status === undefined || s.vault_status === null) && !settledHashes.has((s.hash160_hex || '').replace(/^0x/, '').toLowerCase()));
  const settledSwaps = swaps.filter(s => (s.status !== 'Active' && s.status !== 'ExpiringSoon') || s.is_spent || s.base_claimed || settledHashes.has((s.hash160_hex || '').replace(/^0x/, '').toLowerCase()));

  activeSwaps.sort((a, b) => b.block_height - a.block_height);
  settledSwaps.sort((a, b) => b.block_height - a.block_height);


  const visibleSettledSwaps = settledSwaps.slice(0, currentHistoryLimit);
  const hasMore = settledSwaps.length > currentHistoryLimit;

  let loadMoreHtml = '';
  if (hasMore) {
    const remaining = settledSwaps.length - currentHistoryLimit;
    const nextBatch = Math.min(30, remaining);
    loadMoreHtml = `
      <div class="hist-load-more-container">
        <button type="button" class="hist-load-more-btn" onclick="loadMoreHistory()">
          <span>Load More Swaps (+${nextBatch})</span>
          <span class="hist-load-more-badge">· Showing ${visibleSettledSwaps.length + activeSwaps.length} of ${swaps.length}</span>
        </button>
      </div>
    `;
  }

  const headerSummaryHtml = `
    <div class="hist-panel-summary">
      <div class="hist-summary-left">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><polyline points="12 6 12 12 16 14"></polyline></svg>
        <span class="hist-summary-title">Atomic Swaps Ledger</span>
        <span class="hist-summary-count">${visibleSettledSwaps.length + activeSwaps.length} / ${swaps.length} total</span>
      </div>
      <div class="hist-summary-right">
        ${activeSwaps.length > 0 ? `<span class="hist-pill-active">${activeSwaps.length} Active</span>` : ''}
        <span class="hist-pill-settled">${settledSwaps.length} Settled</span>
      </div>
    </div>
  `;

  historyContainer.innerHTML = headerSummaryHtml + activeSwaps.map(renderActiveCard).join('') + visibleSettledSwaps.map(renderSettledCard).join('') + loadMoreHtml;
}
