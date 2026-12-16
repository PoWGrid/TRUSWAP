// --- Telemetry Polling Loop, Scroll To Top & Lifecycle ---

async function pollExplorerTelemetry() {
  try {
    const [statsRes, blocksRes, mempoolRes, txsRes] = await Promise.all([
      fetch(EXPLORER_BASE + '/api/explorer/stats').then(r => r.ok ? r.json() : null),
      fetch(`${EXPLORER_BASE}/api/blocks?limit=${currentBlocksLimit}`).then(r => r.ok ? r.json() : null),
      fetch(EXPLORER_BASE + '/api/mempool').then(r => r.ok ? r.json() : null),
      fetch(`${EXPLORER_BASE}/api/transactions?limit=${currentTxsLimit}`).then(r => r.ok ? r.json() : null),
    ]);

    if (blocksRes && Array.isArray(blocksRes)) {
      recentBlocksCache = blocksRes;
      renderBlocksFeed(blocksRes);
    }

    const tipEl = document.getElementById('stat-tip-height');
    const tipHashEl = document.getElementById('stat-tip-hash');
    const hdrStatusEl = document.getElementById('header-chain-status');
    const peersEl = document.getElementById('stat-peers-count');
    const hdrPeersEl = document.getElementById('header-peers-badge');
    const mempoolCountEl = document.getElementById('stat-mempool-count');
    const mempoolVolEl = document.getElementById('stat-mempool-vol');
    const hdrMempoolEl = document.getElementById('header-mempool-count');
    const blockTimeEl = document.getElementById('stat-block-time');
    const blockUtcEl = document.getElementById('stat-block-utc');

    if (statsRes) {
      currentTipHeight = statsRes.tip_height || statsRes.current_height || (recentBlocksCache.length > 0 ? recentBlocksCache[0].height : 0);
      lastBlockTimestamp = statsRes.last_block_time || statsRes.latest_block_timestamp || (recentBlocksCache.length > 0 ? recentBlocksCache[0].timestamp : 0);

      const displayTip = currentTipHeight > 0 ? currentTipHeight : (typeof latestBlockHeight !== 'undefined' && latestBlockHeight > 0 ? latestBlockHeight : 0);
      if (tipEl) tipEl.textContent = displayTip > 0 ? '#' + displayTip.toLocaleString() : '#...';
      if (hdrStatusEl && displayTip > 0) hdrStatusEl.textContent = '#' + displayTip.toLocaleString();

      const resolvedHash = statsRes.tip_hash || (recentBlocksCache.length > 0 ? recentBlocksCache[0].hash : '');
      if (tipHashEl && resolvedHash) {
        tipHashEl.textContent = resolvedHash.slice(0, 16) + '...';
        tipHashEl.title = resolvedHash;
      }

      const peerCount = statsRes.peers !== undefined ? statsRes.peers : (statsRes.peer_count !== undefined ? statsRes.peer_count : 0);
      if (peersEl) peersEl.textContent = peerCount + ' Peers';
      if (hdrPeersEl) hdrPeersEl.textContent = peerCount + ' peers';

      const mempoolCount = statsRes.mempool_count !== undefined ? statsRes.mempool_count : (statsRes.cached_transactions_count || 0);
      const mempoolTru = statsRes.mempool_tru !== undefined ? statsRes.mempool_tru : 0;
      if (mempoolCountEl) mempoolCountEl.textContent = mempoolCount + ' TXs';
      if (hdrMempoolEl) hdrMempoolEl.textContent = mempoolCount + ' txs';
      if (mempoolVolEl) mempoolVolEl.textContent = ((mempoolTru || 0).toFixed(2)) + ' TRU pending';

      if (blockTimeEl && lastBlockTimestamp > 0) {
        blockTimeEl.textContent = timeAgo(lastBlockTimestamp);
      }
      if (blockUtcEl && lastBlockTimestamp > 0) {
        const dt = new Date(lastBlockTimestamp * 1000);
        blockUtcEl.textContent = dt.toUTCString().replace('GMT', 'UTC');
      }
    } else if (recentBlocksCache.length > 0) {
      currentTipHeight = recentBlocksCache[0].height;
      lastBlockTimestamp = recentBlocksCache[0].timestamp;
      if (tipEl) tipEl.textContent = '#' + currentTipHeight.toLocaleString();
      if (hdrStatusEl) hdrStatusEl.textContent = '#' + currentTipHeight.toLocaleString();
      if (tipHashEl && recentBlocksCache[0].hash) {
        tipHashEl.textContent = recentBlocksCache[0].hash.slice(0, 16) + '...';
        tipHashEl.title = recentBlocksCache[0].hash;
      }
      if (blockTimeEl && lastBlockTimestamp > 0) {
        blockTimeEl.textContent = timeAgo(lastBlockTimestamp);
      }
      if (blockUtcEl && lastBlockTimestamp > 0) {
        const dt = new Date(lastBlockTimestamp * 1000);
        blockUtcEl.textContent = dt.toUTCString().replace('GMT', 'UTC');
      }
    }

    const mempoolList = (mempoolRes && Array.isArray(mempoolRes.transactions))
      ? mempoolRes.transactions
      : (Array.isArray(mempoolRes) ? mempoolRes : []);
    mempoolTxsCache = mempoolList;
    if (txsRes && Array.isArray(txsRes)) {
      minedTxsCache = txsRes;
    }
    renderTransactionsFeed(mempoolTxsCache, minedTxsCache);
  } catch (err) {
    console.warn('[EXPLORER] Telemetry poll failed:', err);
  }
}

// Tick time ago counters every second across all views
setInterval(() => {
  const blockTimeEl = document.getElementById('stat-block-time');
  const blockUtcEl = document.getElementById('stat-block-utc');
  if (blockTimeEl && lastBlockTimestamp > 0) {
    blockTimeEl.textContent = timeAgo(lastBlockTimestamp);
  }
  if (blockUtcEl && lastBlockTimestamp > 0) {
    const dt = new Date(lastBlockTimestamp * 1000);
    blockUtcEl.textContent = dt.toUTCString().replace('GMT', 'UTC');
  }

  document.querySelectorAll('.live-time-ago[data-timestamp]').forEach(el => {
    const ts = parseInt(el.getAttribute('data-timestamp'), 10);
    if (!isNaN(ts) && ts > 0) {
      el.textContent = timeAgo(ts);
    }
  });
}, 1000);

function syncExplorerFromUrl(skipPushState) {
  const params = new URLSearchParams(window.location.search);
  const txParam = params.get('tx') || params.get('txid');
  const blockParam = params.get('block') || params.get('height') || params.get('hash');
  const addrParam = params.get('address') || params.get('addr');
  const isMempool = params.has('mempool') || params.get('view') === 'mempool' || params.get('tab') === 'mempool';

  if (isMempool) {
    inspectMempool(null, skipPushState);
  } else if (txParam) {
    inspectTx(txParam, skipPushState);
  } else if (blockParam) {
    inspectBlock(blockParam, skipPushState);
  } else if (addrParam) {
    inspectAddress(addrParam, skipPushState);
  } else {
    showLiveFeedView(skipPushState);
  }
}

window.addEventListener('popstate', () => {
  syncExplorerFromUrl(true);
});

// Initial Load & Route Param Checking
window.addEventListener('DOMContentLoaded', () => {
  syncExplorerFromUrl(true);

  const chipLatest = document.getElementById('chip-latest-block');
  if (chipLatest) {
    chipLatest.addEventListener('click', () => {
      if (currentTipHeight > 0) inspectBlock(currentTipHeight);
    });
  }

  const brandEl = document.getElementById('explorer-brand-link');
  if (brandEl) {
    brandEl.addEventListener('click', () => {
      if (window.location.pathname.startsWith('/explorer')) {
        if (window.showLiveFeedView) window.showLiveFeedView();
      } else {
        location.href = '/';
      }
    });
  }

  const searchForm = document.getElementById('explorer-search-form');
  if (searchForm) {
    searchForm.addEventListener('submit', handleExplorerSearch);
  }

  const chipMempool = document.getElementById('chip-mempool');
  if (chipMempool) {
    chipMempool.addEventListener('click', () => {
      inspectMempool();
    });
  }

  const pillMempool = document.getElementById('pill-mempool');
  if (pillMempool) {
    pillMempool.style.cursor = 'pointer';
    pillMempool.addEventListener('click', () => {
      inspectMempool();
    });
  }

  const cardMempool = document.getElementById('card-mempool');
  if (cardMempool) {
    cardMempool.style.cursor = 'pointer';
    cardMempool.addEventListener('click', () => {
      inspectMempool();
    });
  }

  pollExplorerTelemetry();
  setInterval(pollExplorerTelemetry, 3000);
  initScrollToTop();

  // Hide bottom navigation bar ONLY when explicitly marked as relay explorer
  const bottomNav = document.getElementById('mobile-bottom-nav');
  if (bottomNav && document.body && document.body.dataset && document.body.dataset.relay === 'true') {
    bottomNav.style.setProperty('display', 'none', 'important');
    document.body.style.setProperty('padding-bottom', '0px', 'important');
  }
});

// --- Scroll To Top Feature ---
function scrollToTop() {
  window.scrollTo({ top: 0, behavior: 'smooth' });
  if (document.documentElement) document.documentElement.scrollTo({ top: 0, behavior: 'smooth' });
  if (document.body) document.body.scrollTo({ top: 0, behavior: 'smooth' });
}

function initScrollToTop() {
  const btn = document.getElementById('scroll-to-top-btn');
  if (!btn) return;
  btn.addEventListener('click', scrollToTop);

  const checkScroll = () => {
    const scrollPos = window.pageYOffset || document.documentElement.scrollTop || document.body.scrollTop || 0;
    if (scrollPos > 220) {
      btn.classList.add('visible');
    } else {
      btn.classList.remove('visible');
    }
  };

  window.addEventListener('scroll', checkScroll, { passive: true });
  document.addEventListener('scroll', checkScroll, { passive: true });
  checkScroll();
}

// Exports for global inline onclicks
window.showLiveFeedView = showLiveFeedView;
window.inspectTx = inspectTx;
window.inspectBlock = inspectBlock;
window.inspectAddress = inspectAddress;
window.inspectMempool = inspectMempool;
window.handleExplorerSearch = handleExplorerSearch;
window.copyToClipboard = copyToClipboard;
window.scrollToTop = scrollToTop;

