// --- Real-Time Feeds Renderer (Blocks & Transactions) ---

const EXPLORER_FEED_MAX_LIMIT = 100;
let currentBlocksLimit = 30;
let currentTxsLimit = 30;

function loadMoreBlocks() {
  if (currentBlocksLimit >= EXPLORER_FEED_MAX_LIMIT) return;
  currentBlocksLimit = Math.min(EXPLORER_FEED_MAX_LIMIT, currentBlocksLimit + 30);
  pollExplorerTelemetry();
}
window.loadMoreBlocks = loadMoreBlocks;

function loadMoreTransactions() {
  if (currentTxsLimit >= EXPLORER_FEED_MAX_LIMIT) return;
  currentTxsLimit = Math.min(EXPLORER_FEED_MAX_LIMIT, currentTxsLimit + 30);
  pollExplorerTelemetry();
}
window.loadMoreTransactions = loadMoreTransactions;

function renderBlocksFeed(blocks) {
  const container = document.getElementById('feed-blocks-list');
  if (!container || !Array.isArray(blocks)) return;

  const displayedBlocks = blocks.slice(0, currentBlocksLimit);

  if (displayedBlocks.length === 0) {
    if (container.dataset.feedSig !== 'empty') {
      container.dataset.feedSig = 'empty';
      container.innerHTML = `<div style="text-align: center; color: var(--text-dim); padding: 30px;">No blocks in cache yet. Syncing...</div>`;
    }
    return;
  }

  const feedSig = displayedBlocks
    .map(b => `${b.height}:${b.hash}:${b.tx_count}:${b.total_amount_tru || 0}`)
    .join('|') + `|lim=${currentBlocksLimit}`;
  if (container.dataset.feedSig === feedSig) {
    return;
  }
  container.dataset.feedSig = feedSig;

  const isNewTip = lastSeenBlockHash && displayedBlocks[0] && displayedBlocks[0].hash !== lastSeenBlockHash;
  if (displayedBlocks[0]) {
    lastSeenBlockHash = displayedBlocks[0].hash;
  }

  const itemsHtml = displayedBlocks.map((b, idx) => {
    const isNew = isNewTip && idx === 0;
    return `
      <div class="feed-block-item ${isNew ? 'just-added' : ''}" data-inspect-block="${escapeHtml(String(b.height))}" title="Click to inspect Block #${escapeHtml(String(b.height))}">
        <div class="block-item-left">
          <div class="block-height-pill">#${b.height}</div>
          <div class="block-meta-col">
            <span class="block-hash-short" title="${escapeHtml(b.hash)}">${escapeHtml(b.hash.slice(0, 10))}...${escapeHtml(b.hash.slice(-8))}</span>
            <span class="block-time-ago live-time-ago" data-timestamp="${b.timestamp}">${timeAgo(b.timestamp)}</span>
          </div>
        </div>
        <div class="block-item-right">
          <span class="block-txs-badge">${b.tx_count} ${b.tx_count === 1 ? 'tx' : 'txs'}</span>
          <span class="block-vol-text">${(b.total_amount_tru || 0).toFixed(2)} TRU</span>
        </div>
      </div>
    `;
  }).join('');

  const canLoadMoreBlocks = currentBlocksLimit < EXPLORER_FEED_MAX_LIMIT && blocks.length >= currentBlocksLimit;
  const loadMoreBtn = canLoadMoreBlocks
    ? `
    <div style="text-align: center; padding: 10px 0 4px 0;">
      <button type="button" class="mecha-mini-btn" style="height: 32px; padding: 0 16px; font-size: 0.8rem; font-weight: 700; width: 100%; justify-content: center;" data-explorer-action="load-more-blocks">
        Load More Blocks (+${Math.min(30, EXPLORER_FEED_MAX_LIMIT - currentBlocksLimit)})
      </button>
    </div>
  `
    : (displayedBlocks.length > 0 ? `
    <div style="text-align: center; color: var(--text-dim); padding: 10px 0 4px 0; font-size: 0.74rem; font-family: var(--font-mono);">
      Showing ${displayedBlocks.length} latest blocks${currentBlocksLimit >= EXPLORER_FEED_MAX_LIMIT ? ' (max 100)' : ''}
    </div>
  ` : '');

  container.innerHTML = itemsHtml + loadMoreBtn;
}

function renderTransactionsFeed(mempoolTxs, minedTxs) {
  const container = document.getElementById('feed-txs-list');
  if (!container) return;

  let allTxs = [];

  // 1. Mempool Txs first
  if (Array.isArray(mempoolTxs)) {
    for (const m of mempoolTxs) {
      const isEv = isEvolveTx(m);
      allTxs.push({
        txid: m.txid,
        isMempool: true,
        height: null,
        timestamp: m.first_seen_sec,
        amountTru: isEv ? 0.0 : (m.total_out_tru || 0),
        feeTru: (m.fee_tru !== undefined && m.fee_tru !== null) ? Number(m.fee_tru) : 0.0001,
        isEvolve: isEv,
        isHtlc: m.is_htlc,
        isVault: m.is_vault_related,
      });
    }
  }

  // 2. Mined user transactions from dedicated endpoint (or fallback to recent blocks)
  const effectiveMinedTxs = (typeof minedTxs !== 'undefined' && Array.isArray(minedTxs))
    ? minedTxs
    : (typeof minedTxsCache !== 'undefined' && Array.isArray(minedTxsCache) ? minedTxsCache : null);

  if (Array.isArray(effectiveMinedTxs) && effectiveMinedTxs.length > 0) {
    for (const t of effectiveMinedTxs) {
      // Exclude block mint / coinbase transactions from Latest Transactions
      if (t.is_coinbase || t.isCoinbase || t.is_mint || t.isMint) continue;
      if (t.amount_tru === 50.0 && (!t.fee_tru || t.fee_tru === 0) && !t.is_evolve && !t.is_htlc) continue;
      allTxs.push({
        txid: t.txid,
        isMempool: false,
        height: t.height,
        timestamp: t.timestamp,
        amountTru: t.is_evolve ? 0.0 : (t.amount_tru !== undefined ? t.amount_tru : (t.amountTru || 0)),
        feeTru: (t.fee_tru !== undefined && t.fee_tru !== null) ? Number(t.fee_tru) : ((t.feeTru !== undefined && t.feeTru !== null) ? Number(t.feeTru) : 0.0001),
        isEvolve: !!(t.is_evolve || t.isEvolve),
        isHtlc: !!(t.is_htlc || t.isHtlc),
        isVault: false,
      });
      if (allTxs.length >= currentTxsLimit) break;
    }
  } else if (Array.isArray(recentBlocksCache)) {
    for (const b of recentBlocksCache) {
      if (Array.isArray(b.tx_summaries) && b.tx_summaries.length > 0) {
        for (let idx = 0; idx < b.tx_summaries.length; idx++) {
          const s = b.tx_summaries[idx];
          // Index 0 in any TRU block is the coinbase mint; also skip explicit coinbase flags
          if (idx === 0 || s.is_coinbase || s.isCoinbase || s.is_mint) continue;
          if (s.amount_tru === 50.0 && (!s.fee_tru || s.fee_tru === 0) && !s.is_evolve && !s.is_htlc) continue;
          allTxs.push({
            txid: s.txid,
            isMempool: false,
            height: b.height,
            timestamp: b.timestamp,
            amountTru: s.is_evolve ? 0.0 : (s.amount_tru || 0),
            feeTru: (s.fee_tru !== undefined && s.fee_tru !== null) ? Number(s.fee_tru) : 0.0001,
            isEvolve: s.is_evolve,
            isHtlc: s.is_htlc,
            isVault: false,
          });
          if (allTxs.length >= currentTxsLimit) break;
        }
      } else if (Array.isArray(b.txids) && b.txids.length > 1) {
        const userTxs = b.txids.slice(1);
        const userAmount = Math.max(0, (b.total_amount_tru || 0) - 50.0);
        const amountPerTx = userTxs.length > 0 ? (userAmount / userTxs.length) : userAmount;
        for (const txid of userTxs) {
          allTxs.push({
            txid: txid,
            isMempool: false,
            height: b.height,
            timestamp: b.timestamp,
            amountTru: amountPerTx,
            feeTru: 0.0001,
            isEvolve: false,
            isHtlc: false,
            isVault: false,
          });
          if (allTxs.length >= currentTxsLimit) break;
        }
      }
      if (allTxs.length >= currentTxsLimit) break;
    }
  }

  const displayedTxs = allTxs.slice(0, currentTxsLimit);

  if (displayedTxs.length === 0) {
    if (container.dataset.feedSig !== 'empty') {
      container.dataset.feedSig = 'empty';
      container.innerHTML = `<div style="text-align: center; color: var(--text-dim); padding: 30px;">No recent user transactions</div>`;
    }
    return;
  }

  const feedSig = displayedTxs
    .map(t => `${t.txid}:${t.isMempool ? 1 : 0}:${t.height ?? ''}:${t.amountTru}:${t.isEvolve ? 1 : 0}:${t.isHtlc ? 1 : 0}`)
    .join('|') + `|lim=${currentTxsLimit}`;
  if (container.dataset.feedSig === feedSig) {
    return;
  }
  container.dataset.feedSig = feedSig;

  const itemsHtml = displayedTxs.map(t => {
    const feeStr = (t.feeTru !== undefined && t.feeTru !== null && !Number.isNaN(Number(t.feeTru)) ? Number(t.feeTru) : 0.0001).toFixed(4);
    return `
      <div class="feed-tx-item" data-inspect-tx="${escapeHtml(t.txid)}" title="Click to inspect Transaction ${escapeHtml(t.txid)}" style="${t.isEvolve ? 'border-left: 3px solid #a855f7; background: linear-gradient(90deg, rgba(168, 85, 247, 0.06) 0%, rgba(15, 23, 42, 0.6) 100%);' : ''}">
        <div class="tx-item-left">
          <div class="tx-id-row">
            <span class="tx-id-text">${escapeHtml(t.txid.slice(0, 10))}...${escapeHtml(t.txid.slice(-8))}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(t.txid)}">Copy</button>
          </div>
          <div class="tx-badges-row">
            ${t.isMempool ? `
              <span class="badge-confs" style="background: rgba(255, 184, 0, 0.12); color: var(--tru-gold); border-color: rgba(255, 184, 0, 0.3); font-size: 0.65rem; padding: 1px 5px;">MEMPOOL</span>
            ` : `
              <span class="badge-confs" style="font-size: 0.65rem; padding: 1px 5px;">#${t.height}</span>
            `}
            ${t.isHtlc ? '<span class="mini-tag-htlc">HTLC</span>' : ''}
            ${t.isVault ? '<span class="mini-tag-vault">Vault</span>' : ''}
            <span style="font-size: 0.7rem; color: #64748b;" class="live-time-ago" data-timestamp="${t.timestamp}">${timeAgo(t.timestamp)}</span>
          </div>
        </div>
        <div class="tx-item-right" style="align-items: flex-end;">
          ${t.isEvolve ? `
            <div style="display: flex; flex-direction: column; align-items: flex-end; gap: 4px;">
              <span class="badge-ai-evolve" style="background: linear-gradient(135deg, rgba(168, 85, 247, 0.22), rgba(192, 132, 252, 0.12)); color: #d8b4fe; border: 1px solid rgba(168, 85, 247, 0.45); font-size: 0.74rem; font-weight: 700; padding: 2px 8px; border-radius: 6px; box-shadow: 0 0 10px rgba(168, 85, 247, 0.15); display: inline-flex; align-items: center; gap: 4px;">
                EVOLVE
              </span>
              <span style="font-size: 0.72rem; color: #94a3b8; font-weight: 600; font-family: var(--font-mono);">Fee: ${feeStr} <span style="color: var(--tru-gold);">TRU</span></span>
            </div>
          ` : `
            <div class="tx-amount-val">${t.amountTru.toFixed(2)} <span class="unit">TRU</span></div>
            <span style="font-size: 0.7rem; color: var(--accent-cyan); font-weight: 700;">Details ↗</span>
          `}
        </div>
      </div>
    `;
  }).join('');

  const canLoadMoreTxs = currentTxsLimit < EXPLORER_FEED_MAX_LIMIT && allTxs.length >= currentTxsLimit;
  const loadMoreBtn = canLoadMoreTxs
    ? `
    <div style="text-align: center; padding: 10px 0 4px 0;">
      <button type="button" class="mecha-mini-btn" style="height: 32px; padding: 0 16px; font-size: 0.8rem; font-weight: 700; width: 100%; justify-content: center;" data-explorer-action="load-more-txs">
        Load More Transactions (+${Math.min(30, EXPLORER_FEED_MAX_LIMIT - currentTxsLimit)})
      </button>
    </div>
  `
    : (displayedTxs.length > 0 ? `
    <div style="text-align: center; color: var(--text-dim); padding: 10px 0 4px 0; font-size: 0.74rem; font-family: var(--font-mono);">
      Showing ${displayedTxs.length} recent transactions${currentTxsLimit >= EXPLORER_FEED_MAX_LIMIT ? ' (max 100)' : ''}
    </div>
  ` : '');

  container.innerHTML = itemsHtml + loadMoreBtn;
}

