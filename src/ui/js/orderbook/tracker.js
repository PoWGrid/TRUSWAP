// --- In-Progress Swaps & ConfirmationGuard Tracker ---
const pendingTakenSwaps = new Map();

function registerPendingTakeSwap(order) {
  if (!order) return;
  const cleanHash = (order.hash160 || order.hash160_hex || '').replace(/^0x/, '').toLowerCase();
  if (!cleanHash) return;
  const isSol = typeof isSolanaOrder === 'function' ? isSolanaOrder(order) : Boolean((order.chain && order.chain.toLowerCase().includes('solana')) || (order.counter_chain && order.counter_chain.toLowerCase().includes('solana')));
  pendingTakenSwaps.set(cleanHash, {
    hash160_hex: cleanHash,
    direction: (order.side === 'SELL_TRU' || order.side === 'SellTruForBaseUsdc' || order.side === 2) ? 2 : 1,
    chain: isSol ? 'solana' : 'base',
    counter_chain: isSol ? 'solana' : 'base',
    taker_base: isSol ? (order.maker_solana_address || order.makerSolanaAddress || '') : (order.maker_base_address || order.makerBaseAddress || ''),
    amount_tru: Number(order.truAmount) || 0,
    amount_usdc: Number(order.usdcAmount) || Number(order.truAmount) || 0,
    confirmations: 0,
    is_safe: false,
    status: 'Active',
    hours_remaining: 4.0,
    timelock: order.timelock || Math.floor(Date.now() / 1000) + 14400,
    txid: (order.txid && order.txid !== order.id) ? order.txid : '',
    is_mine: true,
    timestamp: Date.now()
  });

  renderActiveSwapsTracker();

  // Highlight tracker panel and scroll smoothly
  const trackerEl = document.getElementById('active-swaps-tracker');
  if (trackerEl) {
    trackerEl.style.display = 'block';
    trackerEl.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    const card = trackerEl.querySelector('.in-progress-deal-card');
    if (card) {
      card.classList.add('deal-highlight');
      setTimeout(() => card.classList.remove('deal-highlight'), 2000);
    }
  }
}
window.registerPendingTakeSwap = registerPendingTakeSwap;

function getActiveInProgressSwaps() {
  const swaps = (historicalLedgerData && historicalLedgerData.swaps) ? historicalLedgerData.swaps : [];
  const list = [];
  const seenHashes = new Set();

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

  for (const s of swaps) {
    const cleanH = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
    if ((s.status !== 'Active' && s.status !== 'ExpiringSoon') || s.is_spent || s.spent_by_txid || s.base_claimed) continue;
    if (settledHashes.has(cleanH)) continue;
    if (s.vault_status >= 1) continue;
    // An open limit order in the orderbook (unmatched, 0 funds locked on TRU or Base) is NOT an in-progress swap!
    // But if on-chain locks exist (s.txid on TRU or s.base_swap_id on Base/Solana), or order is matched, it is actively in-progress!
    const myBase = (typeof vaultData !== 'undefined' && vaultData && vaultData.base_address) ? vaultData.base_address.toLowerCase() : '';
    const mySol = (typeof vaultData !== 'undefined' && vaultData && vaultData.solana_address) ? vaultData.solana_address.toLowerCase() : '';
    const hasValidTakerBase = Boolean(s.taker_base && s.taker_base.length > 0 && !s.taker_base.startsWith('chain:') && s.taker_base.toLowerCase() !== myBase);
    const hasValidTakerSol = Boolean(s.taker_solana_address && s.taker_solana_address.length > 0 && s.taker_solana_address.toLowerCase() !== mySol);
    const isMatched = Boolean(s.is_matched || s.vault_step >= 2 || hasValidTakerBase || hasValidTakerSol);
    const hasTargetLock = typeof hasCounterchainLock === 'function'
      ? hasCounterchainLock(s)
      : Boolean(s.base_lock_tx || s.base_claimed);
    if (!s.txid && !hasTargetLock && (!isMatched || s.vault_step === 1)) continue;

    const isMine = s.is_mine || (typeof myCreatedOrders !== 'undefined' && myCreatedOrders.has(cleanH)) || pendingTakenSwaps.has(cleanH);
    if (!isMine) continue;

    if (!seenHashes.has(cleanH)) {
      seenHashes.add(cleanH);
      list.push(s);
    }
  }

  const now = Date.now();
  for (const [hash, pending] of pendingTakenSwaps.entries()) {
    if (now - pending.timestamp > 1800000 || settledHashes.has(hash)) {
      pendingTakenSwaps.delete(hash);
      continue;
    }
    if (!seenHashes.has(hash)) {
      list.push(pending);
    } else {
      pendingTakenSwaps.delete(hash);
    }
  }

  return list;
}

function renderActiveSwapsTracker() {
  const trackerEl = document.getElementById('active-swaps-tracker');
  const badgeEl = document.getElementById('tab-inprogress-badge');
  const activeDeals = getActiveInProgressSwaps();

  if (badgeEl) {
    badgeEl.innerText = activeDeals.length;
    if (typeof adjustButtonContentFit === 'function') {
      adjustButtonContentFit();
    }
  }

  if (!trackerEl) return;

  if (activeDeals.length === 0 || currentFilter === 'history' || currentFilter === 'ledger') {
    if (trackerEl.style.display !== 'none') trackerEl.style.display = 'none';
    if (activeDeals.length === 0 && trackerEl.innerHTML !== '') setHtmlIfChanged(trackerEl, '');
    return;
  }

  if (trackerEl.style.display !== 'block') trackerEl.style.display = 'block';

  let html = `
    <div class="tracker-panel-header">
      <div class="tracker-panel-title-group">
        <span class="tracker-pulse-dot"></span>
        <span class="tracker-panel-title">Active Swaps in Progress</span>
        <span class="tracker-panel-count-badge">${activeDeals.length} ACTIVE</span>
      </div>
      <div class="tracker-guard-capsule">
        <span>Guard:</span> <strong>≥ 6 TRU Blocks</strong>
      </div>
    </div>
  `;

  for (const s of activeDeals) {
    html += renderTrackerCard(s);
  }

  setHtmlIfChanged(trackerEl, html);
}

