function ensureAutomationAuditModalDom() {
  if (document.getElementById('automation-audit-modal')) return;

  const modalHtml = `
    <div id="automation-audit-modal" onclick="if(event.target === this) closeAutomationAuditModal()">
      <div class="audit-modal-dialog">
        <div class="audit-modal-led-bar">
          <span class="led-pill led-pill-1"></span>
          <span class="led-pill led-pill-2"></span>
          <span class="led-pill led-pill-3"></span>
          <span class="led-pill led-pill-4"></span>
          <span class="led-pill led-pill-5"></span>
        </div>
        <div class="audit-modal-header">
          <div class="audit-header-title-group">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="margin-right: 6px;"><polyline points="22 12 18 12 15 21 9 3 6 12 2 12"></polyline></svg>
            <div>
              <div class="audit-header-title">Swap Execution Audit</div>
              <div class="audit-header-subtitle" id="audit-modal-subtitle">Atomic Swap Details</div>
            </div>
          </div>
          <button type="button" class="audit-modal-close-btn" onclick="closeAutomationAuditModal()" title="Close (Esc)">✕</button>
        </div>

        <div class="audit-modal-body">
          <div class="audit-timeline">
            <div class="audit-timeline-title">
              <span>Execution Steps (5 Stages)</span>
              <span id="audit-stage-status-badge" style="font-family: var(--font-mono); color: #00c8e0; font-weight: 800;">ACTIVE</span>
            </div>
            <div id="audit-timeline-steps"></div>
          </div>

          <div class="audit-console-wrap">
            <div class="audit-console-bar">
              <span class="audit-console-heading">
                <span class="tracker-automation-pulse"></span>
                Event Stream
              </span>
              <div class="audit-console-tools">
                <button type="button" class="audit-tool-btn" id="audit-btn-autoscroll" onclick="toggleAutoScrollLogs()">Auto-Scroll: ON</button>
                <button type="button" class="audit-tool-btn" onclick="copyAutomationLogsToClipboard()">Copy Logs</button>
              </div>
            </div>
            <div class="audit-console" id="audit-modal-console"></div>
          </div>
        </div>

        <div class="audit-modal-footer">
          <div class="audit-footer-status" id="audit-footer-watcher-text">
            TRU SPV &amp; HTLC Autonomous Watcher
          </div>
        </div>
      </div>
    </div>
  `;

  document.body.insertAdjacentHTML('beforeend', modalHtml);

  // Esc key listener
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && activeAuditModalHash) {
      closeAutomationAuditModal();
    }
  });
}

function findAuditModalSwap(hashClean) {
  if (!hashClean) return {};
  const cleanH = String(hashClean).replace(/^0x/, '').toLowerCase();

  const allLedger = (typeof historicalLedgerData !== 'undefined' && historicalLedgerData && Array.isArray(historicalLedgerData.swaps)) ? historicalLedgerData.swaps : [];
  const fromLedger = allLedger.find(s => (s.hash160_hex || '').replace(/^0x/, '').toLowerCase() === cleanH);
  if (fromLedger) return fromLedger;

  const active = typeof getActiveInProgressSwaps === 'function' ? getActiveInProgressSwaps() : [];
  const fromActive = active.find(s => (s.hash160_hex || '').replace(/^0x/, '').toLowerCase() === cleanH);
  if (fromActive) return fromActive;

  if (typeof pendingTakenSwaps !== 'undefined' && pendingTakenSwaps.has(cleanH)) {
    return pendingTakenSwaps.get(cleanH);
  }

  if (typeof ordersMap !== 'undefined' && ordersMap) {
    for (const [k, v] of ordersMap.entries()) {
      if ((v.hash160 || '').toLowerCase() === cleanH || (v.id || '').toLowerCase() === cleanH || k.toLowerCase() === cleanH) {
        const isSol = (typeof isSolanaOrder === 'function' && isSolanaOrder(v)) ||
          v.chain === 'solana' ||
          Boolean(v.solanaSwapId || v.solana_swap_id || v.makerSolanaAddress || v.takerSolanaAddress);
        const isOrderBuy = (v.side === 'BUY_TRU' || v.side === 'BuyTruWithBaseUsdc' || v.side === 'BuyTruWithSolanaUsdc' || v.side === 'BUY');
        const fallbackDir = (typeof isMyOrder === 'function' && !isMyOrder(v))
          ? (isOrderBuy ? 1 : 2)
          : (isOrderBuy ? 2 : 1);
        return {
          hash160_hex: v.hash160 || cleanH,
          id: v.id || k,
          chain: v.chain || v.counterChain || (isSol ? 'solana' : ''),
          solana_swap_id: v.solanaSwapId || v.solana_swap_id || '',
          maker_solana_address: v.makerSolanaAddress || v.maker_solana_address || '',
          taker_solana_address: v.takerSolanaAddress || v.taker_solana_address || '',
          direction: v.direction || fallbackDir,
          amount_tru: v.truAmount || v.amountTru || v.amount_tru || 0,
          amount_usdc: v.usdcAmount || v.amountUsdc || v.amount_usdc || 0,
          txid: v.txid || '',
          base_swap_id: v.baseSwapId || v.base_swap_id || '',
          base_lock_tx: v.baseLockTx || v.base_lock_tx || '',
          beneficiary: isSol
            ? (v.makerSolanaAddress || v.takerSolanaAddress || v.makerBaseAddress || v.takerBaseAddress || '')
            : (v.makerBaseAddress || v.takerBaseAddress || ''),
          confirmations: v.confirmations || 0,
          status: v.status || (v.isMatched ? 'Matched' : 'Open'),
        };
      }
    }
  }

  return {};
}

function updateAuditModalTimeline() {
  if (!activeAuditModalHash) return;
  const modal = document.getElementById('automation-audit-modal');
  if (!modal || (!modal.classList.contains('open') && modal.style.display !== 'flex')) return;

  const currentSwap = findAuditModalSwap(activeAuditModalHash);

  const subEl = document.getElementById('audit-modal-subtitle');
  if (subEl) {
    const side = currentSwap.direction === 2 ? 'BUY TRU' : 'SELL TRU';
    const truAmt = Number(currentSwap.amount_tru) || 0;
    const usdcAmt = Number(currentSwap.amount_usdc) || truAmt;
    if (truAmt > 0) {
      subEl.innerText = `${side} (${truAmt.toFixed(4)} TRU ↔ ${usdcAmt.toFixed(2)} USDC) | Hash: 0x${activeAuditModalHash.slice(0, 10)}...`;
    }
  }

  renderAutomationTimeline(currentSwap);
}

function openAutomationAuditModal(hash160) {
  ensureAutomationAuditModalDom();
  activeAuditModalHash = String(hash160 || '').replace(/^0x/, '').toLowerCase();

  const modal = document.getElementById('automation-audit-modal');
  if (!modal) return;

  modal.classList.add('open');
  modal.style.display = 'flex';
  document.body.classList.add('modal-open');

  updateAuditModalTimeline();
  renderAutomationConsole();
}

function closeAutomationAuditModal() {
  const modal = document.getElementById('automation-audit-modal');
  if (modal) {
    modal.classList.remove('open');
    modal.style.display = '';
  }
  document.body.classList.remove('modal-open');
  activeAuditModalHash = null;
}

