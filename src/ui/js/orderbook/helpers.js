// --- Dual On-Chain Orderbook & Swaps Ledger ---

// Security sanitizers to prevent DOM XSS and attribute injection (VULN-07)
function sanitizeHex(str) {
  if (!str) return '';
  return String(str).replace(/[^a-fA-F0-9xX]/g, '');
}
function sanitizeJsArg(str) {
  if (str === null || str === undefined) return '';
  return String(str).replace(/[^a-zA-Z0-9_\-.:]/g, '');
}
function sanitizeAttr(str) {
  if (str === null || str === undefined) return '';
  return String(str)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}
window.sanitizeHex = sanitizeHex;
window.sanitizeJsArg = sanitizeJsArg;
window.sanitizeAttr = sanitizeAttr;

// --- My Orders Tracking (Global) ---
const myCreatedOrders = new Set();
try {
  const saved = JSON.parse(localStorage.getItem('my_truswap_orders') || '[]');
  saved.forEach(id => myCreatedOrders.add(id));
} catch (e) { }

function addMyCreatedOrder(hash160, id) {
  if (hash160) myCreatedOrders.add(hash160);
  if (id) myCreatedOrders.add(id);
  try {
    localStorage.setItem('my_truswap_orders', JSON.stringify(Array.from(myCreatedOrders)));
  } catch (e) { }
}
window.addMyCreatedOrder = addMyCreatedOrder;

function isSolanaOrder(o) {
  if (!o) return false;
  const chainCandidate = String(o.counter_chain || o.counterChain || o.chain || o.source_chain || o.sourceChain || '').toLowerCase();
  if (chainCandidate.includes('base')) return false;
  if (chainCandidate.includes('solana')) return true;
  return !!((o.maker_solana_address || o.makerSolanaAddress) && !(o.maker_base_address || o.makerBaseAddress));
}
window.isSolanaOrder = isSolanaOrder;

// --- Claimed Base Swaps Tracking ---
const claimedBaseSwaps = new Set();
try {
  const savedClaimed = JSON.parse(localStorage.getItem('claimed_base_swaps') || '[]');
  savedClaimed.forEach(id => claimedBaseSwaps.add(id.toLowerCase()));
} catch (e) { }
window.claimedBaseSwaps = claimedBaseSwaps;

function markBaseSwapAsClaimed(id, hash160) {
  if (id) {
    const cId = id.toLowerCase().replace(/^0x/, '');
    claimedBaseSwaps.add(cId);
    claimedBaseSwaps.add('0x' + cId);
  }
  if (hash160) {
    const cH = hash160.toLowerCase().replace(/^0x/, '');
    claimedBaseSwaps.add(cH);
    claimedBaseSwaps.add('0x' + cH);
  }
  try {
    localStorage.setItem('claimed_base_swaps', JSON.stringify(Array.from(claimedBaseSwaps)));
  } catch (e) { }
}
window.markBaseSwapAsClaimed = markBaseSwapAsClaimed;

const checkedBaseSwaps = new Set();
async function checkBaseSwapClaimed(swapId, hash160) {
  if (!swapId || swapId.length < 64) return;
  const cleanId = swapId.toLowerCase().replace(/^0x/, '');
  if (checkedBaseSwaps.has(cleanId)) return;
  checkedBaseSwaps.add(cleanId);
  try {
    const tok = window.SERVER_SESSION_TOKEN || (typeof sessionToken !== 'undefined' ? sessionToken : '') || window.sessionToken || '';
    const qs = `swap_id=${encodeURIComponent(cleanId)}` + (hash160 ? `&hash160=${encodeURIComponent(hash160)}` : '');
    const res = await fetch(`/api/swap/base-status?${qs}`, {
      method: 'GET',
      headers: tok ? { 'X-Session-Token': tok } : {}
    });
    if (!res.ok) {
      checkedBaseSwaps.delete(cleanId);
      return;
    }
    const json = await res.json();
    if (json && json.success && json.exists && json.claimed === true) {
      markBaseSwapAsClaimed(cleanId, hash160 || json.hash160);
      if (typeof renderTradeHistory === 'function') renderTradeHistory();
    }
  } catch (e) {
    checkedBaseSwaps.delete(cleanId);
    console.warn('Check Base claimed error:', e);
  }
}
window.checkBaseSwapClaimed = checkBaseSwapClaimed;

function isMyOrder(o) {
  if (!o) return false;
  const cleanHash = (o.hash160 || '').replace(/^0x/, '').toLowerCase();
  const cleanId = (o.id || '').replace(/^0x/, '').toLowerCase();
  if (cleanHash && (myCreatedOrders.has(cleanHash) || myCreatedOrders.has('0x' + cleanHash) || myCreatedOrders.has(o.hash160))) return true;
  if (cleanId && (myCreatedOrders.has(cleanId) || myCreatedOrders.has('0x' + cleanId) || myCreatedOrders.has(o.id))) return true;
  if (o.makerBaseAddress && typeof vaultData !== 'undefined' && vaultData && vaultData.base_address && o.makerBaseAddress.toLowerCase() === vaultData.base_address.toLowerCase()) return true;
  if (o.makerSolanaAddress && typeof vaultData !== 'undefined' && vaultData && vaultData.solana_address && o.makerSolanaAddress === vaultData.solana_address) return true;
  if (o.makerTruPubkey && typeof vaultData !== 'undefined' && vaultData && vaultData.pubkey && o.makerTruPubkey.toLowerCase() === vaultData.pubkey.toLowerCase()) return true;
  if (o.makerTruAddress && typeof vaultData !== 'undefined' && vaultData && vaultData.address && o.makerTruAddress === vaultData.address) return true;
  return false;
}
window.isMyOrder = isMyOrder;

async function cancelOrder(orderId, hash160) {
  const cleanId = (orderId && orderId !== 'undefined' && orderId !== 'null') ? String(orderId).replace(/^0x/, '').toLowerCase() : null;
  const cleanHash = (hash160 && hash160 !== 'undefined' && hash160 !== 'null') ? String(hash160).replace(/^0x/, '').toLowerCase() : null;
  const targetId = cleanId || cleanHash;
  if (!targetId) return;

  const inflight = (cancelOrder._inflight = cancelOrder._inflight || new Set());
  if (inflight.has(targetId)) return;
  inflight.add(targetId);

  if (typeof showToast === 'function') showToast("✓ Cancelling order...");

  try {
    // Wait for local node confirmation before mutating local order state
    const cancelData = await sendSocketAction('cancel_order', { id: targetId, hash160: cleanHash || cleanId });
    if (cancelData && cancelData.success === false) {
      throw new Error(cancelData.error || 'Order cancellation rejected');
    }

    const idsToPurge = [cleanId, cleanHash].filter(Boolean);
    for (const [k, v] of Array.from(ordersMap.entries())) {
      const vId = (v.id || '').replace(/^0x/, '').toLowerCase();
      const vHash = (v.hash160 || '').replace(/^0x/, '').toLowerCase();
      if (idsToPurge.includes(k.toLowerCase()) || idsToPurge.includes(vId) || idsToPurge.includes(vHash)) {
        ordersMap.delete(k);
      }
    }
    for (const item of Array.from(myCreatedOrders)) {
      const cItem = item.replace(/^0x/, '').toLowerCase();
      if (idsToPurge.includes(cItem)) {
        myCreatedOrders.delete(item);
      }
    }
    try {
      localStorage.setItem('my_truswap_orders', JSON.stringify(Array.from(myCreatedOrders)));
    } catch (e) { }

    if (typeof showToast === 'function') showToast("✓ Order cancelled successfully");
    renderOrderbook();
    renderActiveSwapsTracker();
    if (typeof fetchVaultStatus === 'function') {
      fetchVaultStatus(true);
    }
    if (typeof currentFilter !== 'undefined' && currentFilter === 'history' && typeof renderTradeHistory === 'function') {
      renderTradeHistory();
    }
  } catch (e) {
    console.warn("Local node cancel request error:", e);
    if (typeof showToast === 'function') {
      showToast(`Failed to cancel order: ${(e && e.message) ? e.message : 'Request rejected'}`, 'error');
    }
    renderOrderbook();
    renderActiveSwapsTracker();
  } finally {
    inflight.delete(targetId);
  }
}
window.cancelOrder = cancelOrder;

function formatRemainingTime(timelockSec) {
  if (!timelockSec || timelockSec <= 0) return '—';
  const nowSec = Math.floor(Date.now() / 1000);
  const diffSec = timelockSec - nowSec;
  const fullDateStr = new Date(timelockSec * 1000).toLocaleString();

  if (diffSec <= 0) {
    return `<span style="color: var(--accent-red); font-weight: 600;" title="Expired at: ${fullDateStr}">Expired</span>`;
  }

  const hours = Math.floor(diffSec / 3600);
  const minutes = Math.floor((diffSec % 3600) / 60);

  let formatted = '';
  if (hours > 0) {
    formatted = `${hours}h ${minutes}m`;
  } else {
    formatted = `${minutes}m`;
  }

  const colorStyle = hours < 2
    ? 'color: var(--tru-gold); font-weight: 600;'
    : 'color: #94a3b8;';

  return `<span style="${colorStyle}" title="Expires at: ${fullDateStr}">${formatted}</span>`;
}

// --- Shared Swap Recovery & Lock Metadata Helpers ---
function hasKnownSwapUsdc(s) {
  return Boolean(s && s.amount_usdc !== undefined && s.amount_usdc !== null && Number(s.amount_usdc) > 0);
}

/** True only when the counter-chain HTLC lock tx or settlement is confirmed (never from precomputed swap IDs alone). */
function hasCounterchainLock(s) {
  return Boolean(s && (s.base_lock_tx || s.base_claimed || s.status === 'Claimed' || s.vault_status === 1));
}

function getSwapChainInfo(s) {
  const isSolana = Boolean(
    s && (
      s.chain === 'solana' ||
      (s.chain && s.chain.toLowerCase().includes('solana')) ||
      (s.counter_chain && s.counter_chain.toLowerCase().includes('solana')) ||
      (s.source_chain && s.source_chain.toLowerCase().includes('solana')) ||
      (s.solana_swap_id && s.solana_swap_id.length > 0) ||
      (s.taker_base && !s.taker_base.startsWith('0x') && !s.taker_base.startsWith('chain:') && s.taker_base.length > 25) ||
      (s.beneficiary && !s.beneficiary.startsWith('0x') && !s.beneficiary.startsWith('chain:') && s.beneficiary.length > 25) ||
      (s.maker_solana_address && s.maker_solana_address.length > 25) ||
      (s.taker_solana_address && s.taker_solana_address.length > 25)
    )
  );
  return {
    isSolana,
    chainLabel: isSolana ? 'Solana' : 'Base',
    networkLabel: isSolana ? 'Solana' : (typeof BASE_NETWORK_NAME !== 'undefined' ? BASE_NETWORK_NAME : 'Base')
  };
}

function getSwapBeneficiary(s) {
  if (!s) return '';
  const { isSolana } = getSwapChainInfo(s);
  const raw = isSolana
    ? (s.taker_solana_address || s.maker_solana_address || s.taker_base || s.beneficiary || '')
    : (s.taker_base || s.maker_base_address || s.taker_solana_address || s.beneficiary || '');
  const trimmed = String(raw).trim();
  return trimmed.startsWith('chain:') ? '' : trimmed;
}

function renderAutoStatusNoteHtml(waitReason, fallbackText, toneClass) {
  const text = escapeHtml(String(waitReason || fallbackText || 'Autonomous engine active'));
  const tone = toneClass ? ` ${sanitizeAttr(toneClass)}` : 'note-info';
  return `<div class="hist-status-note ${tone}" title="${text}">${text}</div>`;
}

window.hasKnownSwapUsdc = hasKnownSwapUsdc;
window.getSwapChainInfo = getSwapChainInfo;
window.getSwapBeneficiary = getSwapBeneficiary;
window.renderAutoStatusNoteHtml = renderAutoStatusNoteHtml;

