function renderUtxoTable(utxos) {
  const tbody = document.getElementById('utxo-table-body');
  if (!tbody) return;

  const sig = JSON.stringify((utxos || []).map(u => [u.txid, u.vout, u.amount_tru, u.block_height, u.confirmations]));
  if (sig === lastUtxosSig) return;
  lastUtxosSig = sig;

  if (!utxos || utxos.length === 0) {
    tbody.innerHTML = `<tr><td colspan="4" style="text-align: center; color: var(--text-dim); padding: 24px;">No unspent outputs in local vault yet. Deposit TRU to fund atomic swaps.</td></tr>`;
    return;
  }

  tbody.innerHTML = utxos.map(u => {
    const shortTxid = u.txid.length > 16 ? `${u.txid.slice(0, 7)}...${u.txid.slice(-5)}` : u.txid;
    const outpoint = `${shortTxid}:${u.vout}`;
    const safeTxid = escapeHtml(sanitizeIdentifier(u.txid));
    const safeOutpoint = escapeHtml(outpoint);
    const isMempool = !u.block_height || u.block_height === 0 || u.confirmations === 0 || u.is_mempool;
    const blockDisplay = isMempool 
      ? `<span style="color: var(--tru-gold); font-size: 0.75rem;">Mempool</span>`
      : `#${u.block_height}`;
    const confBadge = isMempool
      ? `<span class="badge-confs" style="color: #ffb800; background: rgba(255,184,0,0.1); border-color: rgba(255,184,0,0.4); font-weight: 700;">Mempool</span>`
      : `<span class="badge-confs">✓ ${u.confirmations} confs</span>`;

    return `
      <tr>
        <td style="font-family: var(--font-mono); font-weight: 700; color: #38bdf8; text-align: center; cursor: pointer;" title="Click to view transaction in TRU Explorer" onclick="if(typeof openTruTxModal==='function') openTruTxModal('${safeTxid}', event)">${safeOutpoint} </td>
        <td style="font-family: var(--font-mono); font-weight: 700; color: #00f0ff; text-align: center;">${blockDisplay}</td>
        <td style="font-family: var(--font-mono); font-weight: 700; color: #ffb800; text-align: center;">${u.amount_tru.toFixed(4)} TRU</td>
        <td style="text-align: center;">${confBadge}</td>
      </tr>
    `;
  }).join('');
}

function openVaultModal(tab = 'deposit') {
  document.body.classList.add('modal-open');
  document.getElementById('vault-modal').classList.add('open');
  switchVaultTab(tab);
  fetchVaultStatus(true);
}

function closeVaultModal() {
  toggleSecureFlag(false);
  document.body.classList.remove('modal-open');
  document.getElementById('vault-modal').classList.remove('open');
  const statusBox = document.getElementById('modal-withdraw-status');
  if (statusBox) statusBox.style.display = 'none';
  if (currentFilter === 'mempool') {
    renderMempoolRows(mempoolData.transactions);
  } else {
    renderOrderbook();
  }
  exportRevealed.privhex = false;
  exportRevealed.privwif = false;
  exportRevealed.mnemonic = false;
  exportRevealed.base_priv = false;
  if (vaultExportData) renderVaultExport();
  vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;
}

function toggleSecureFlag(enable) {
  const tok = window.SERVER_SESSION_TOKEN || window.sessionToken || "";
  if (!tok) return;
  fetch('/api/vault/secure_flag', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Session-Token': tok },
    body: JSON.stringify({ secure: !!enable })
  }).catch(() => {});
}
window.toggleSecureFlag = toggleSecureFlag;

function switchVaultTab(tab) {
  const tabs = ['deposit', 'withdraw', 'utxos', 'export'];
  tabs.forEach(t => {
    const btn = document.getElementById(`vtab-btn-${t}`);
    const pane = document.getElementById(`vtab-pane-${t}`);
    if (btn) btn.classList.toggle('active', t === tab);
    if (pane) pane.classList.toggle('active', t === tab);
  });

  if (tab !== 'export') {
    exportRevealed.privhex = false;
    exportRevealed.privwif = false;
    exportRevealed.mnemonic = false;
    exportRevealed.base_priv = false;
    if (vaultExportData && typeof renderVaultExport === 'function') renderVaultExport();
    vaultExportData = null;
    if (typeof exportKeysData !== 'undefined') exportKeysData = null;
  }

  if (tab === 'deposit') {
    toggleSecureFlag(false);
    setTimeout(() => renderVaultQrCode(true), 50);
  } else if (tab === 'withdraw') {
    toggleSecureFlag(false);
    validateWithdrawInput();
  } else if (tab === 'utxos') {
    toggleSecureFlag(false);
  } else if (tab === 'export') {
    toggleSecureFlag(true);
    fetchVaultExport();
  }
}

function handleExportSocketResponse(data, err) {
  const container = document.getElementById('export-content-container');
  const errorBox = document.getElementById('export-error-box');
  const loadingBox = document.getElementById('export-loading-box');

  const baseContainer = document.getElementById('base-export-content-container');
  const baseErrorBox = document.getElementById('base-export-error-box');
  const baseLoadingBox = document.getElementById('base-export-loading-box');

  const solContainer = document.getElementById('solana-export-content-container');
  const solErrorBox = document.getElementById('solana-export-error-box');
  const solLoadingBox = document.getElementById('solana-export-loading-box');

  if (loadingBox) loadingBox.style.display = 'none';
  if (baseLoadingBox) baseLoadingBox.style.display = 'none';
  if (solLoadingBox) solLoadingBox.style.display = 'none';

  if (data) {
    vaultExportData = data;
    if (container) container.style.display = 'block';
    if (errorBox) errorBox.style.display = 'none';
    if (baseContainer) baseContainer.style.display = 'block';
    if (baseErrorBox) baseErrorBox.style.display = 'none';
    if (solContainer) solContainer.style.display = 'block';
    if (solErrorBox) solErrorBox.style.display = 'none';
    renderVaultExport();
    renderBaseExport();
    renderSolanaExport();
  } else {
    if (container) container.style.display = 'none';
    if (errorBox) {
      errorBox.style.display = 'block';
      errorBox.innerText = `Export error: ${err || "Failed to retrieve credentials"}`;
    }
    if (baseContainer) baseContainer.style.display = 'none';
    if (baseErrorBox) {
      baseErrorBox.style.display = 'block';
      baseErrorBox.innerText = `Base export error: ${err || "Failed to retrieve credentials"}`;
    }
    if (solContainer) solContainer.style.display = 'none';
    if (solErrorBox) {
      solErrorBox.style.display = 'block';
      solErrorBox.innerText = `Solana export error: ${err || "Failed to retrieve credentials"}`;
    }
  }
}
window.handleExportSocketResponse = handleExportSocketResponse;

