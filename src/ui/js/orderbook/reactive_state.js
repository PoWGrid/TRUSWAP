// --- Reactive Orderbook State Management (Fed by Local Backend WebSocket) ---

function applyOrderAdded(o) {
  if (!o) return;
  const tru = Number(o.amount_tru) || 0;
  const usdc = Number(o.amount_usdc) || 0;
  if (usdc <= 0 && tru <= 0) return;
  const cleanHash = o.hash160_hex ? o.hash160_hex.replace(/^0x/, '').toLowerCase() : (o.hash160 ? o.hash160.replace(/^0x/, '').toLowerCase() : '');
  const canonicalId = cleanHash || o.order_id || o.id;

  const isSol = isSolanaOrder(o);

  const order = {
    id: o.order_id || o.id || canonicalId,
    side: (o.side === 'BuyTruWithBaseUsdc' || o.side === 'BuyTruWithSolanaUsdc' || o.side === 'BUY_TRU' || o.side === 'BUY') ? 'BUY_TRU' : 'SELL_TRU',
    truAmount: tru,
    usdcAmount: usdc,
    price: (tru > 0) ? (usdc / tru) : (o.price || 1.0),
    total: usdc,
    hash160: cleanHash,
    timelock: o.timelock,
    isLive: !o.is_matched && !o.taker_base_address && !o.taker_solana_address && o.is_active !== false,
    isMatched: !!o.is_matched || !!(o.taker_base_address && o.taker_base_address.length > 0) || !!(o.taker_solana_address && o.taker_solana_address.length > 0),
    isFundedOnBase: !!(o.is_funded_on_base || o.isFundedOnBase),
    isFundedOnSolana: !!(o.is_funded_on_solana || o.isFundedOnSolana),
    counterChain: isSol ? 'solana' : 'base',
    chain: isSol ? 'solana' : 'base',
    baseSwapId: (!isSol ? (o.id || o.order_id) : ''),
    sourceChain: isSol ? 'Solana' : 'Base',
    makerBaseAddress: o.maker_base_address || o.makerBaseAddress,
    makerSolanaAddress: isSol ? (o.maker_solana_address || o.makerSolanaAddress) : null,
    makerTruAddress: o.maker_tru_address || '',
    makerTruPubkey: o.maker_tru_pubkey || (o.maker_tru_address && o.maker_tru_address.length === 66 ? o.maker_tru_address : null),
  };
  ordersMap.set(canonicalId, order);
  renderActiveSwapsTracker();
  renderOrderbook();
}

function applyOrderRemoved(orderId) {
  if (!orderId) return;
  const clean = String(orderId).replace(/^0x/, '').toLowerCase();
  ordersMap.delete(clean);
  for (const [k, v] of ordersMap.entries()) {
    const vId = String((v && v.id) || '').replace(/^0x/i, '').toLowerCase();
    const vHash = String((v && v.hash160) || '').replace(/^0x/i, '').toLowerCase();
    const kNorm = String(k || '').replace(/^0x/i, '').toLowerCase();
    if (vId === clean || vHash === clean || kNorm === clean) {
      ordersMap.delete(k);
    }
  }
  if (myCreatedOrders && myCreatedOrders.has(clean)) {
    myCreatedOrders.delete(clean);
    try {
      localStorage.setItem('my_truswap_orders', JSON.stringify(Array.from(myCreatedOrders)));
    } catch (e) { }
  }
  renderActiveSwapsTracker();
  renderOrderbook();
}

function applyOrderMatched(data) {
  if (!data) return;
  const cleanId = (data.order_id || '').replace(/^0x/, '').toLowerCase();
  const cleanHash = (data.hash160 || '').replace(/^0x/, '').toLowerCase();
  for (const [k, v] of ordersMap.entries()) {
    const vId = String((v && v.id) || '').replace(/^0x/i, '').toLowerCase();
    const vHash = String((v && v.hash160) || '').replace(/^0x/i, '').toLowerCase();
    const kNorm = String(k || '').replace(/^0x/i, '').toLowerCase();
    if ((cleanId && (vId === cleanId || kNorm === cleanId)) || (cleanHash && (vHash === cleanHash || kNorm === cleanHash))) {
      v.isMatched = true;
      v.isLive = false;
      if (data.taker_base) v.takerBaseAddress = data.taker_base;
      if (data.taker_solana) v.takerSolanaAddress = data.taker_solana;
      if (data.taker_tru) v.takerTruPubkey = data.taker_tru;
    }
  }
  renderActiveSwapsTracker();
  renderOrderbook();
}

function applyOrderbookSnapshot(orders) {
  ordersMap.clear();
  const activeSwaps = getActiveInProgressSwaps();
  const inProgressHashes = new Set(activeSwaps.map(s => (s.hash160_hex || '').replace(/^0x/, '').toLowerCase()));
  const inProgressIds = new Set(activeSwaps.map(s => (s.txid || s.base_swap_id || s.id || '').replace(/^0x/, '').toLowerCase()));

  if (Array.isArray(orders)) {
    for (const o of orders) {
      const cleanH = (o.hash160_hex || o.hash160 || '').replace(/^0x/, '').toLowerCase();
      const cleanId = (o.order_id || o.id || '').replace(/^0x/, '').toLowerCase();
      if (inProgressHashes.has(cleanH) || inProgressIds.has(cleanId)) {
        continue;
      }
      applyOrderAdded(o);
    }
  }
  renderActiveSwapsTracker();
  renderOrderbook();
}

// Initial bootstrap on load (all subsequent orderbook and swaps ledger updates arrive via WebSocket)
setTimeout(fetchOrderbookFromApi, 100);

// Global exports for inline HTML onclick handlers and socket.js
window.setOrderFilter = setOrderFilter;
window.renderOrderbook = renderOrderbook;
window.renderTradeHistory = renderTradeHistory;
window.renderMempoolRows = renderMempoolRows;
window.fetchOrderbookFromApi = fetchOrderbookFromApi;
window.applyOrderAdded = applyOrderAdded;
window.applyOrderRemoved = applyOrderRemoved;
window.applyOrderMatched = applyOrderMatched;
window.applyOrderbookSnapshot = applyOrderbookSnapshot;

