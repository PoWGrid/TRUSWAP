// --- TRUSWAP Configuration & Global State ---
var BASE_CHAIN_ID = 8453; // Base Mainnet (84532 when --testnet)
var BASE_EXPLORER_URL = "https://basescan.org";
var BASE_NETWORK_NAME = "Base";
var IS_TESTNET = false;
var BASE_HTLC_ADDR = "0x4D493a165A1d002a521BD1FC77c4088C785Daf8e";
var BASE_USDC_ADDR = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
var RELAY_NODE_URL = "wss://tru.powgrid.xyz/orderbook";

var ws = null;
var ordersMap = new Map();
var currentFilter = 'all';
var swapDirection = 'buy'; // 'buy' = Buy TRU, 'sell' = Sell TRU


var vaultData = {
  address: "",
  balance_atoms: 0,
  balance_tru: 0,
  confirmed_atoms: 0,
  confirmed_tru: 0,
  unconfirmed_atoms: 0,
  unconfirmed_tru: 0,
  base_address: "",
  base_eth_balance: 0,
  base_usdc_balance: 0,
  utxo_count: 0,
  utxos: []
};

var qrRenderedForAddr = null;
var exportKeysData = null;
var exportRevealed = { privhex: false, privwif: false, mnemonic: false, base_priv: false };
var mempoolData = { count: 0, txs: [], total_size: 0 };
var mempoolTimer = null;
var historicalLedgerData = null;


// --- DOM & String Utility Helpers ---
function escapeHtml(str) {
  if (typeof str !== 'string') return '';
  return str.replace(/[&<>"']/g, function(m) {
    switch (m) {
      case '&': return '&amp;';
      case '<': return '&lt;';
      case '>': return '&gt;';
      case '"': return '&quot;';
      case "'": return '&#39;';
      default: return m;
    }
  });
}

function sanitizeIdentifier(str) {
  if (str === null || str === undefined) return '';
  return String(str).replace(/[^a-zA-Z0-9:_\-\.]/g, '');
}
window.sanitizeIdentifier = sanitizeIdentifier;

function setTextIfChanged(idOrEl, newText) {
  const el = (typeof idOrEl === 'string') ? document.getElementById(idOrEl) : idOrEl;
  if (!el || el.innerText === newText) return;
  el.innerText = newText;
}

const _lastRenderedHtmlMap = new WeakMap();

function setHtmlIfChanged(idOrEl, newHtml) {
  const el = (typeof idOrEl === 'string') ? document.getElementById(idOrEl) : idOrEl;
  if (!el) return;
  if (_lastRenderedHtmlMap.get(el) === newHtml || el.innerHTML === newHtml) {
    _lastRenderedHtmlMap.set(el, newHtml);
    return;
  }
  _lastRenderedHtmlMap.set(el, newHtml);
  el.innerHTML = newHtml;
}

function updateTruBalanceDisplay(confirmedTru, unconfirmedTru) {
  const el = document.getElementById('tru-balance');
  if (!el) return;
  const c = Number(confirmedTru) || 0;
  const u = Number(unconfirmedTru) || 0;
  if (u > 0) {
    setHtmlIfChanged(el, `<span class="vault-balance-main">${c.toFixed(8)}</span><span class="vault-pending-delta">(+${u.toFixed(8)})</span>`);
  } else {
    _lastRenderedHtmlMap.delete(el);
    setTextIfChanged(el, c.toFixed(8));
  }
}

