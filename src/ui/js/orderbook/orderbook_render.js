function renderOrderbook() {
  const tbody = document.getElementById('orderbook-rows');
  if (!tbody) return;

  if (currentFilter === 'mempool') {
    renderMempoolRows(mempoolData.transactions);
    fetchMempoolData();
    return;
  }
  if (currentFilter === 'history' || currentFilter === 'ledger') {
    renderTradeHistory();
    return;
  }
  if (currentFilter === 'inprogress') {
    renderInProgressRows();
    return;
  }

  updateTableHeaders(currentFilter);

  // Extract and process deduplicated orders
  const seenOrderKeys = new Set();
  const allOrders = [];

  const activeSwaps = getActiveInProgressSwaps();
  const inProgressHashes = new Set(activeSwaps.map(s => (s.hash160_hex || '').replace(/^0x/, '').toLowerCase()));
  const inProgressIds = new Set(activeSwaps.map(s => (s.txid || s.base_swap_id || s.id || '').replace(/^0x/, '').toLowerCase()));

  for (const o of ordersMap.values()) {
    if (!o) continue;
    // The public orderbook displays active open live orders only (not matched, not in progress, valid amounts)
    if (!o.isLive || o.isMatched) continue;
    if (!o.truAmount || Number(o.truAmount) <= 0 || !o.usdcAmount || Number(o.usdcAmount) <= 0) continue;
    const cleanHash = (o.hash160 || '').replace(/^0x/, '').toLowerCase();
    const cleanId = (o.id || '').replace(/^0x/, '').toLowerCase();
    if (inProgressHashes.has(cleanHash) || inProgressIds.has(cleanId)) continue;
    if (cleanHash && typeof historicalLedgerData !== 'undefined' && historicalLedgerData && historicalLedgerData.swaps) {
      const isSettled = historicalLedgerData.swaps.some(s => {
        const h = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
        return h === cleanHash && (s.status === 'Claimed' || s.status === 'Refunded' || s.status === 'Expired' || s.status === 'Aborted' || s.is_spent || s.base_claimed || s.vault_status >= 1);
      });
      if (isSettled) continue;
    }
    const uid = cleanHash || o.id;
    if (!uid || seenOrderKeys.has(uid)) continue;
    seenOrderKeys.add(uid);
    allOrders.push(o);
  }
  const asks = [];
  const bids = [];

  allOrders.forEach(o => {
    const tru = Number(o.truAmount) || 0;
    const usdc = Number(o.usdcAmount) || 0;
    const price = (tru > 0 && usdc > 0) ? (usdc / tru) : (o.price || 1.0);
    const total = usdc > 0 ? usdc : (price * tru);

    const processed = {
      ...o,
      truAmount: tru,
      usdcAmount: usdc,
      price: price,
      total: total
    };

    if (o.side === 'SELL_TRU') {
      asks.push(processed);
    } else {
      bids.push(processed);
    }
  });

  // Sort Asks ascending (lowest price first for calculation of cumulative volume)
  const asksAsc = [...asks].sort((a, b) => a.price - b.price);
  let cumAsk = 0;
  asksAsc.forEach(o => {
    cumAsk += o.truAmount;
    o.cumAmount = cumAsk;
  });
  const totalAskVol = cumAsk > 0 ? cumAsk : 1.0;

  // Sort Bids descending (highest price first for calculation of cumulative volume)
  const bidsDesc = [...bids].sort((a, b) => b.price - a.price);
  let cumBid = 0;
  bidsDesc.forEach(o => {
    cumBid += o.truAmount;
    o.cumAmount = cumBid;
  });
  const totalBidVol = cumBid > 0 ? cumBid : 1.0;

  // Calculate market spread
  const bestAsk = asksAsc.length > 0 ? asksAsc[0].price : 0;
  const bestBid = bidsDesc.length > 0 ? bidsDesc[0].price : 0;
  let spreadStr = "—";
  let lastPriceStr = "$1.0000";

  if (bestAsk > 0 && bestBid > 0) {
    const diff = (bestAsk - bestBid);
    const pct = ((diff / bestAsk) * 100).toFixed(2);
    spreadStr = `$${diff.toFixed(4)} (${pct}%)`;
    lastPriceStr = `$${bestAsk.toFixed(4)}`;
  } else if (bestAsk > 0) {
    lastPriceStr = `$${bestAsk.toFixed(4)}`;
  } else if (bestBid > 0) {
    lastPriceStr = `$${bestBid.toFixed(4)}`;
  }

  const renderAskRow = (o) => {
    const depthPct = Math.min(100, Math.round((o.cumAmount / totalAskVol) * 100));
    const isMine = isMyOrder(o);
    const safeBaseSwapId = sanitizeJsArg(o.baseSwapId || o.id);
    const safeHash160 = sanitizeHex(o.hash160);
    const safeId = sanitizeJsArg(o.id);
    let actionBtn = "";
    if (isMine) {
      if (o.isMatched) {
        actionBtn = `<span class="ob-status-capsule" style="background: rgba(245, 158, 11, 0.2); color: #f59e0b; border: 1px solid #f59e0b; padding: 2px 6px; border-radius: 4px; font-size: 0.7rem; font-weight: 700;">IN PROGRESS</span>`;
      } else {
        actionBtn = `<button class="ob-btn-trade ob-btn-cancel" onclick="cancelOrder('${safeId}', '${safeHash160}')" title="Cancel your order">Cancel</button>`;
      }
    } else {
      if (o.isMatched) {
        actionBtn = `<span class="ob-status-capsule" style="background: rgba(245, 158, 11, 0.2); color: #f59e0b; border: 1px solid #f59e0b; padding: 2px 6px; border-radius: 4px; font-size: 0.7rem; font-weight: 700;">MATCHED</span>`;
      } else {
        actionBtn = `<button class="ob-btn-trade ob-btn-buy" onclick="takeOrder('${safeHash160}')">Buy</button>`;
      }
    }

    const isSol = isSolanaOrder(o);
    const netBadge = isSol
      ? `<span class="ob-net-badge ob-net-sol">SOL</span>`
      : `<span class="ob-net-badge ob-net-base">BASE</span>`;

    return `
      <tr class="ob-row ob-row-ask" style="background: linear-gradient(to left, rgba(244, 63, 94, 0.16) ${depthPct}%, transparent ${depthPct}%);" onclick="fillTradeForm(${o.price}, ${o.truAmount}, 'buy', '${isSol ? 'solana' : 'base'}')" title="Click to fill Trade Form (Buy)">
        <td class="ob-cell-price ob-price-ask">
          <span class="price-val">$${o.price.toFixed(4)}</span>
          ${netBadge}
        </td>
        <td class="ob-cell-amount" style="text-align: right;">${o.truAmount.toFixed(4)}</td>
        <td class="ob-cell-total" style="text-align: right;">$${o.total.toFixed(2)}</td>
        <td class="ob-cell-action" style="text-align: center;" onclick="event.stopPropagation()">
          ${actionBtn}
        </td>
      </tr>
    `;
  };

  const renderBidRow = (o) => {
    const depthPct = Math.min(100, Math.round((o.cumAmount / totalBidVol) * 100));
    const isMine = isMyOrder(o);
    const safeHash160 = sanitizeHex(o.hash160);
    const safeId = sanitizeJsArg(o.id);
    let actionBtn = "";
    if (isMine) {
      if (o.isMatched) {
        actionBtn = `<span class="ob-status-capsule" style="background: rgba(245, 158, 11, 0.2); color: #f59e0b; border: 1px solid #f59e0b; padding: 2px 6px; border-radius: 4px; font-size: 0.7rem; font-weight: 700;">IN PROGRESS</span>`;
      } else {
        actionBtn = `<button class="ob-btn-trade ob-btn-cancel" onclick="cancelOrder('${safeId}', '${safeHash160}')" title="Cancel your order">Cancel</button>`;
      }
    } else {
      if (o.isMatched) {
        actionBtn = `<span class="ob-status-capsule" style="background: rgba(245, 158, 11, 0.2); color: #f59e0b; border: 1px solid #f59e0b; padding: 2px 6px; border-radius: 4px; font-size: 0.7rem; font-weight: 700;">MATCHED</span>`;
      } else {
        actionBtn = `<button class="ob-btn-trade ob-btn-sell" onclick="takeOrder('${safeHash160}')">Sell</button>`;
      }
    }

    const isSol = isSolanaOrder(o);
    const netBadge = isSol
      ? `<span class="ob-net-badge ob-net-sol">SOL</span>`
      : `<span class="ob-net-badge ob-net-base">BASE</span>`;

    return `
      <tr class="ob-row ob-row-bid" style="background: linear-gradient(to left, rgba(0, 230, 118, 0.16) ${depthPct}%, transparent ${depthPct}%);" onclick="fillTradeForm(${o.price}, ${o.truAmount}, 'sell', '${isSol ? 'solana' : 'base'}')" title="Click to fill Trade Form (Sell)">
        <td class="ob-cell-price ob-price-bid">
          <span class="price-val">$${o.price.toFixed(4)}</span>
          ${netBadge}
        </td>
        <td class="ob-cell-amount" style="text-align: right;">${o.truAmount.toFixed(4)}</td>
        <td class="ob-cell-total" style="text-align: right;">$${o.total.toFixed(2)}</td>
        <td class="ob-cell-action" style="text-align: center;" onclick="event.stopPropagation()">
          ${actionBtn}
        </td>
      </tr>
    `;
  };

  if (currentFilter === 'asks') {
    if (asksAsc.length === 0) {
      setHtmlIfChanged(tbody, `<tr><td colspan="4" style="text-align: center; color: var(--text-dim); padding: 25px; font-size: 0.85rem;">—</td></tr>`);
      return;
    }
    setHtmlIfChanged(tbody, asksAsc.map(renderAskRow).join(''));
    return;
  }

  if (currentFilter === 'bids') {
    if (bidsDesc.length === 0) {
      setHtmlIfChanged(tbody, `<tr><td colspan="4" style="text-align: center; color: var(--text-dim); padding: 25px; font-size: 0.85rem;">—</td></tr>`);
      return;
    }
    setHtmlIfChanged(tbody, bidsDesc.map(renderBidRow).join(''));
    return;
  }

  // Dual Orderbook (book) - Pure CEX Style (like Binance / TradingView):
  // 1. Asks at top: sorted descending (highest price at top, lowest/best ask at bottom touching the spread)
  // 2. Center Spread line: Last price and current spread
  // 3. Bids at bottom: sorted descending (highest/best bid at top touching the spread, lowest at bottom)
  let html = '';

  const asksForDual = [...asksAsc].sort((a, b) => b.price - a.price);
  if (asksForDual.length > 0) {
    html += asksForDual.map(renderAskRow).join('');
  } else {
    html += `<tr class="ob-empty-row"><td colspan="4" style="text-align: center; color: var(--text-dim); padding: 12px; font-size: 0.75rem;">—</td></tr>`;
  }

  // 2. Spread & Market Price Divider
  html += `
    <tr class="ob-spread-row">
      <td colspan="4">
        <div class="ob-spread-badge">
          <div class="ob-spread-price">
            ${lastPriceStr} <span class="ob-spread-unit">USDC</span>
          </div>
          <div class="ob-spread-info">
            Spread: <strong style="color: #cbd5e1;">${spreadStr}</strong>
          </div>
        </div>
      </td>
    </tr>
  `;

  // 3. Bids (Buys)
  if (bidsDesc.length > 0) {
    html += bidsDesc.map(renderBidRow).join('');
  } else {
    html += `<tr class="ob-empty-row"><td colspan="4" style="text-align: center; color: var(--text-dim); padding: 12px; font-size: 0.75rem;">—</td></tr>`;
  }

  setHtmlIfChanged(tbody, html);
}

// Render Trade History of on-chain swaps in responsive vertical card interface
let currentHistoryLimit = 30;

