// --- WebSocket Client & Connection Lifecycle ---
let latestBlockHeight = 0;
let latestPeerCount = 0;
let latestVerifiedHeight = 0;
let latestTargetHeight = 0;
let latestSwapCount = 0;

function updateHeaderChainDisplay() {
  const dotScanner = document.getElementById('dot-scanner');
  const statusEl = document.getElementById('header-chain-status');
  const peersEl = document.getElementById('header-peers-badge');
  if (!statusEl) return;

  const isSyncing = latestTargetHeight > 0 && latestVerifiedHeight > 0 && latestVerifiedHeight < latestTargetHeight;
  const currentTip = isSyncing ? latestVerifiedHeight : Math.max(latestVerifiedHeight, latestTargetHeight, latestBlockHeight);

  if (currentTip > 0) {
    latestBlockHeight = Math.max(latestBlockHeight, currentTip);
    refreshUtxoConfirmations();
  }

  if (peersEl) {
    setTextIfChanged(peersEl, `${latestPeerCount} ${latestPeerCount === 1 ? 'peer' : 'peers'}`);
  }

  const finalTip = currentTip > 0 ? currentTip : latestBlockHeight;
  if (finalTip > 0) {
    setTextIfChanged(statusEl, `#${finalTip.toLocaleString()}`);
  } else {
    setTextIfChanged(statusEl, `#...`);
  }

  const scannerPill = document.getElementById('pill-scanner');
  if (isSyncing) {
    const pct = ((latestVerifiedHeight / latestTargetHeight) * 100).toFixed(1);
    if (scannerPill) {
      scannerPill.title = `TRU Blockchain & Ledger • Syncing ${pct}% (#${latestVerifiedHeight.toLocaleString()} / #${latestTargetHeight.toLocaleString()})`;
    }
    if (dotScanner && dotScanner.className !== 'chain-peer-dot syncing') {
      dotScanner.className = 'chain-peer-dot syncing';
    }
  } else {
    if (scannerPill) {
      scannerPill.title = `TRU Blockchain & Ledger (Tip #${finalTip.toLocaleString()})`;
    }
    if (dotScanner && dotScanner.className !== 'chain-peer-dot active') {
      dotScanner.className = 'chain-peer-dot active';
    }
  }
}

function refreshUtxoConfirmations() {
  if (!vaultData || !vaultData.utxos || latestBlockHeight <= 0) return;
  let changed = false;
  for (const u of vaultData.utxos) {
    if (u.block_height > 0) {
      const newConfs = latestBlockHeight >= u.block_height ? (latestBlockHeight - u.block_height + 1) : 1;
      if (u.confirmations !== newConfs) {
        u.confirmations = newConfs;
        changed = true;
      }
    }
  }
  if (changed) {
    renderUtxoTable(vaultData.utxos);
  }
}

let wsReconnectTimer = null;

function initWebSocket() {
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
    return;
  }

  if (wsReconnectTimer) {
    clearTimeout(wsReconnectTimer);
    wsReconnectTimer = null;
  }

  if (ws) {
    try {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onclose = null;
      ws.onerror = null;
      ws.close();
    } catch (_) {}
    ws = null;
  }

  const host = window.location.host;
  const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  const wsUrl = `${protocol}//${host}/ws`;

  const dot = document.getElementById('dot-ws');
  const text = document.getElementById('text-ws');

  try {
    ws = new WebSocket(wsUrl);
    window.ws = ws;
    window.truswapSocket = ws;

    ws.onopen = () => {
      if (dot) dot.className = "status-dot active";
      if (text) text.innerText = "Online";
      console.log("[WS] Connected to local daemon");
      const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
      if (tok) {
        ws.send(JSON.stringify({ action: "auth", token: tok }));
      }
      ws.send(JSON.stringify({ action: "req_vault_status", token: tok }));
      ws.send(JSON.stringify({ action: "req_vault_accounts", token: tok }));
      ws.send(JSON.stringify({ action: "req_mempool", token: tok }));
      ws.send(JSON.stringify({ action: "req_swaps_ledger", token: tok }));
      ws.send(JSON.stringify({ action: "req_orderbook", token: tok }));
      ws.send(JSON.stringify({ action: "req_automation_logs", token: tok }));
    };

    ws.onmessage = (event) => {
      try {
        const msg = JSON.parse(event.data);
        handleJsonMessage(msg);
      } catch (err) {
        console.warn("[WS] Invalid message received:", event.data, err);
      }
    };

    ws.onclose = () => {
      if (dot) dot.className = "status-dot";
      if (text) text.innerText = "Offline";
      for (const [id, pending] of pendingActionResolvers.entries()) {
        clearTimeout(pending.timer);
        pending.reject(new Error("WebSocket disconnected before action completed"));
      }
      pendingActionResolvers.clear();
      if (!wsReconnectTimer) {
        wsReconnectTimer = setTimeout(initWebSocket, 2500);
      }
    };

    ws.onerror = (err) => {
      console.debug("[WS] Connection status:", err);
    };
  } catch (e) {
    console.warn("[WS] Connection init error:", e);
    if (!wsReconnectTimer) {
      wsReconnectTimer = setTimeout(initWebSocket, 3000);
    }
  }
}

let actionReqCounter = 0;
const pendingActionResolvers = new Map();

function sendSocketAction(action, payload = {}) {
  return new Promise((resolve, reject) => {
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      return reject(new Error("Local node WebSocket is disconnected. Reconnecting..."));
    }
    const req_id = ++actionReqCounter;
    const timer = setTimeout(() => {
      if (pendingActionResolvers.has(req_id)) {
        pendingActionResolvers.delete(req_id);
        reject(new Error(`Action '${action}' timed out waiting for daemon response`));
      }
    }, 60000);

    const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
    pendingActionResolvers.set(req_id, { resolve, reject, timer, action });
    ws.send(JSON.stringify({
      action,
      req_id,
      token: tok,
      payload
    }));
  });
}
window.sendSocketAction = sendSocketAction;

function requestVaultExportOverSocket(token) {
  if (!ws || ws.readyState !== WebSocket.OPEN) {
    console.warn("[SOCKET] Local node WebSocket is not connected for export");
    return false;
  }
  ws.send(JSON.stringify({
    action: "req_vault_export",
    token: token || sessionToken || ""
  }));
  return true;
}
window.requestVaultExportOverSocket = requestVaultExportOverSocket;
window.initWebSocket = initWebSocket;

