function renderInProgressRows() {
  updateTableHeaders('inprogress');
  const tbody = document.getElementById('orderbook-rows');
  if (!tbody) return;

  const activeDeals = getActiveInProgressSwaps();
  if (activeDeals.length === 0) {
    setHtmlIfChanged(tbody, `<tr><td colspan="6" style="text-align: center; color: var(--text-dim); padding: 40px;">No swaps currently in progress. Take a Buy or Sell order to initiate an atomic swap!</td></tr>`);
    return;
  }

  setHtmlIfChanged(tbody, activeDeals.map(s => {
    const isBuy = s.direction === 2;
    const sideBadge = isBuy
      ? `<span class="tracker-deal-badge-side side-buy" style="font-size: 0.7rem;">BUY TRU</span>`
      : `<span class="tracker-deal-badge-side side-sell" style="font-size: 0.7rem;">SELL TRU</span>`;
    const truAmt = Number(s.amount_tru) || 0;
    const knownUsdc = typeof hasKnownSwapUsdc === 'function' ? hasKnownSwapUsdc(s) : Boolean(Number(s.amount_usdc) > 0);
    const usdcAmt = knownUsdc ? Number(s.amount_usdc) : truAmt;
    const usdcDisplay = knownUsdc ? usdcAmt.toFixed(2) : '—';
    const confs = Number(s.confirmations) || 0;
    const isSafe = s.is_safe || confs >= 6;
    const timeDisplay = s.hours_remaining ? `~${s.hours_remaining.toFixed(1)}h` : 'Active';
    const cleanHash = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
    const chainInfo = typeof getSwapChainInfo === 'function'
      ? getSwapChainInfo(s)
      : { isSolana: false, chainLabel: 'Base' };
    const isSolana = chainInfo.isSolana;
    const chainLabel = chainInfo.chainLabel;
    const hasBaseSwap = typeof hasCounterchainLock === 'function'
      ? hasCounterchainLock(s)
      : Boolean(s.base_lock_tx || s.base_claimed);

    const baseLockTx = s.base_lock_tx || '';
    const truLockTx = s.txid || '';
    let txBadges = '';
    if (baseLockTx) {
      const safeBaseTx = sanitizeJsArg(baseLockTx);
      const shortB = safeBaseTx.startsWith('0x') ? `${safeBaseTx.slice(0, 6)}...${safeBaseTx.slice(-4)}` : `${safeBaseTx.slice(0, 4)}...${safeBaseTx.slice(-4)}`;
      const solCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
      const lockLink = typeof getExplorerTxUrl === 'function'
        ? getExplorerTxUrl(isSolana, safeBaseTx)
        : (isSolana ? `https://explorer.solana.com/tx/${safeBaseTx}${solCluster}` : `${BASE_EXPLORER_URL}/tx/${safeBaseTx}`);
      txBadges += `<a href="${escapeHtml(lockLink)}" target="_blank" rel="noopener noreferrer" class="tracker-step-tx tracker-link-base" style="font-size: 0.65rem; padding: 1px 4px;" title="${chainLabel} Lock TX" onclick="event.stopPropagation()">${chainLabel}: ${escapeHtml(shortB)} ↗</a> `;
    }
    if (truLockTx) {
      const safeTruLockTx = escapeHtml(sanitizeIdentifier(truLockTx));
      const shortT = `${safeTruLockTx.slice(0, 6)}...${safeTruLockTx.slice(-4)}`;
      txBadges += `<span class="tracker-step-tx tracker-link-tru copyable-tx" style="font-size: 0.65rem; padding: 1px 4px; cursor: pointer;" onclick="openTruTxModal('${safeTruLockTx}', event)" title="View TRU Transaction in Built-in Explorer">TRU: ${shortT} </span>`;
    }

    let confStatus = isSafe
      ? `<span style="color: #10b981; font-weight: 700;"> ${confs}/6 [SAFE]</span>`
      : `<span style="color: #fbbf24; font-weight: 700;"> ${confs}/6 blocks (${Math.round((confs / 6) * 100)}%)</span>`;

    const waitTitle = escapeHtml(String(s.wait_reason || 'Autonomous swap engine active'));
    let actionBtn = `<span style="color: ${isSafe ? '#10b981' : '#fbbf24'}; font-size: 0.72rem; font-family: var(--font-mono);" title="${waitTitle}">${isSafe ? 'Auto-claiming' : `Confirming (${confs}/6)`}</span>`;
    if (s.status === 'Expired' || (Number(s.timelock) > 0 && Number(s.hours_remaining) <= 0)) {
      actionBtn = `<span style="color: #f87171; font-size: 0.72rem; font-family: var(--font-mono);" title="${waitTitle}">Auto-refunding</span>`;
    } else if (isBuy && s.is_mine && !hasBaseSwap) {
      actionBtn = isSafe
        ? `<span style="color: #38bdf8; font-size: 0.72rem; font-family: var(--font-mono);" title="${waitTitle}">Auto-locking ${chainLabel}</span>`
        : `<span style="color: #94a3b8; font-size: 0.72rem; font-family: var(--font-mono);" title="${waitTitle}">Confirming (${confs}/6)</span>`;
    } else if (isBuy && s.is_mine && isSafe) {
      actionBtn = `<span style="color: #10b981; font-size: 0.72rem; font-family: var(--font-mono);" title="${waitTitle}">Auto-claiming TRU</span>`;
    }

    return `
      <tr class="ob-history-row" style="background: rgba(0, 240, 255, 0.04); border-left: 3px solid ${isSafe ? '#10b981' : '#00f0ff'};">
        <td style="padding-left: 14px;">${sideBadge}</td>
        <td>
          ${confStatus}
          ${txBadges ? `<div style="display: flex; gap: 4px; margin-top: 4px; flex-wrap: wrap;">${txBadges}</div>` : ''}
        </td>
        <td style="text-align: right; font-family: var(--font-mono); font-weight: 700; color: #fff;">${truAmt.toFixed(4)}</td>
        <td style="text-align: right; font-family: var(--font-mono); font-weight: 700; color: var(--tru-gold);">${usdcDisplay}</td>
        <td style="font-family: var(--font-mono); color: #94a3b8;">${timeDisplay}</td>
        <td style="text-align: center;">${actionBtn}</td>
      </tr>
    `;
  }).join(''));
}

function setOrderFilter(filter) {
  currentFilter = filter;
  document.querySelectorAll('.filter-tabs .tab-btn').forEach(btn => btn.classList.remove('active'));
  const activeBtn = document.getElementById('tab-' + filter);
  if (activeBtn) activeBtn.classList.add('active');

  const historyContainer = document.getElementById('trade-history-container');
  const tableContainer = document.querySelector('.table-container.orderbook-frame');
  const trackerEl = document.getElementById('active-swaps-tracker');

  if (filter === 'history' || filter === 'ledger') {
    if (tableContainer) tableContainer.style.display = 'none';
    if (trackerEl) trackerEl.style.display = 'none';
    if (historyContainer) historyContainer.style.display = 'flex';
    renderTradeHistory();
  } else {
    if (historyContainer) historyContainer.style.display = 'none';
    if (tableContainer) tableContainer.style.display = '';

    if (filter === 'mempool') {
      renderMempoolRows(mempoolData.transactions);
      fetchMempoolData();
    } else if (filter === 'inprogress') {
      renderInProgressRows();
    } else {
      renderOrderbook();
    }
    renderActiveSwapsTracker();
  }
}

function fetchMempoolData() {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify({ action: "req_mempool" }));
  }
}

function renderMempoolRows(txs) {
  updateTableHeaders('mempool');
  const tbody = document.getElementById('orderbook-rows');
  if (!tbody) return;
  if (!txs || txs.length === 0) {
    setHtmlIfChanged(tbody, `<tr><td colspan="8" style="text-align: center; color: var(--text-dim); padding: 35px;">Mempool is currently empty. Listening for incoming transactions...</td></tr>`);
    return;
  }

  const nowSec = Math.floor(Date.now() / 1000);
  setHtmlIfChanged(tbody, txs.map(t => {
    let typeBadge = '';
    if (t.is_htlc) {
      typeBadge = `<span class="ob-badge-capsule ob-capsule-htlc"> ATOMIC HTLC</span>`;
    } else if (t.is_vault_related) {
      typeBadge = `<span class="ob-badge-capsule ob-capsule-vault"> VAULT</span>`;
    } else {
      typeBadge = `<span class="ob-badge-capsule ob-capsule-p2p">P2P TRANSFER</span>`;
    }

    const elapsedSec = Math.max(0, nowSec - (t.first_seen_sec || nowSec));
    const netAmount = (t.target_amount_tru !== undefined && t.target_amount_tru > 0) ? t.target_amount_tru : t.total_out_tru;

    let changeDesc = `<span class="ob-meta-cell">${t.outputs_count} out</span>`;
    if (t.change_amount_tru && t.change_amount_tru > 0) {
      changeDesc = `<span class="ob-meta-cell">${t.outputs_count} out <span style="color: rgba(255,255,255,0.7);">(+${t.change_amount_tru.toFixed(2)} chg)</span></span>`;
    }

    const safeTxid = escapeHtml(sanitizeIdentifier(t.txid));
    return `
      <tr>
        <td style="text-align: left; padding-left: 12px;">${typeBadge}</td>
        <td><span class="ob-net-channel"><strong>Mempool</strong></span></td>
        <td><span class="ob-amount-tru">${netAmount.toFixed(4)} TRU</span></td>
        <td>${changeDesc}</td>
        <td class="ob-meta-cell">${t.inputs_count} in (${t.size_bytes || Math.max(180, (t.inputs_count * 148) + (t.outputs_count * 34) + 10)} B)</td>
        <td class="mempool-first-seen-cell ob-meta-cell" data-first-seen="${t.first_seen_sec || nowSec}">${elapsedSec}s ago</td>
        <td><span class="ob-txid-link copyable-tx" style="cursor: pointer;" onclick="openTruTxModal('${safeTxid}', event)" title="View in Built-in Explorer">${escapeHtml(t.txid.slice(0, 8))}...${escapeHtml(t.txid.slice(-6))} </span></td>
        <td><span class="ob-status-capsule status-awaiting"> AWAITING BLOCK</span></td>
      </tr>
    `;
  }).join(''));
}

// Lightweight local 1s timer to dynamically tick countdowns
setInterval(() => {
  const nowSec = Math.floor(Date.now() / 1000);
  if (currentFilter === 'mempool') {
    document.querySelectorAll('.mempool-first-seen-cell').forEach(el => {
      const fs = parseInt(el.dataset.firstSeen || '0', 10);
      if (fs > 0) {
        const age = Math.max(0, nowSec - fs);
        el.textContent = `${age}s ago`;
      }
    });
  } else {
    document.querySelectorAll('.orderbook-expiry-cell').forEach(el => {
      const tl = parseInt(el.dataset.timelock || '0', 10);
      if (tl > 0) {
        el.innerHTML = formatRemainingTime(tl);
      }
    });
  }
}, 1000);

function updateScannerTelemetry() {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify({ action: "req_swaps_ledger" }));
  }
}

function fetchOrderbookFromApi() {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify({ action: "req_orderbook" }));
    ws.send(JSON.stringify({ action: "req_swaps_ledger" }));
  }
}

