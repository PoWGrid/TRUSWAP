// --- Solana Key Export ---
async function fetchSolanaExport() {
  const container = document.getElementById('solana-export-content-container');
  const errorBox = document.getElementById('solana-export-error-box');
  const loadingBox = document.getElementById('solana-export-loading-box');

  if (vaultExportData && vaultExportData.solana_priv_key_base58) {
    if (loadingBox) loadingBox.style.display = 'none';
    if (container) container.style.display = 'block';
    if (errorBox) errorBox.style.display = 'none';
    renderSolanaExport();
    return;
  }

  if (loadingBox) loadingBox.style.display = 'block';
  if (container) container.style.display = 'none';
  if (errorBox) errorBox.style.display = 'none';

  if (typeof requestVaultExportOverSocket === 'function' && ws && ws.readyState === WebSocket.OPEN) {
    const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
    if (requestVaultExportOverSocket(tok)) {
      return;
    }
  }

  if (loadingBox) loadingBox.style.display = 'none';
  if (container) container.style.display = 'none';
  if (errorBox) {
    errorBox.style.display = 'block';
    errorBox.innerText = "Solana export error: WebSocket connection is not open";
  }
}

function renderSolanaExport() {
  if (!vaultExportData) return;
  const solAddrEl = document.getElementById('solana-export-addr-val');
  if (solAddrEl) solAddrEl.innerText = vaultExportData.solana_address || (vaultData ? vaultData.solana_address : 'N/A');

  const privEl = document.getElementById('solana-export-priv-val');
  const btn = document.getElementById('btn-toggle-solana-priv-modal');
  if (privEl && btn) {
    if (solanaExportRevealed.priv) {
      privEl.innerText = vaultExportData.solana_priv_key_base58 || 'N/A';
      privEl.classList.remove('export-blur');
      btn.innerText = "Hide";
    } else {
      privEl.innerText = "••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••";
      privEl.classList.add('export-blur');
      btn.innerText = "Show";
    }
  }

  const mnemEl = document.getElementById('solana-export-mnemonic-val');
  const btnMnem = document.getElementById('btn-toggle-solana-mnemonic');
  if (mnemEl && btnMnem) {
    if (solanaExportRevealed.mnemonic) {
      mnemEl.innerText = vaultExportData.base_mnemonic || vaultExportData.mnemonic || 'N/A';
      mnemEl.classList.remove('export-blur');
      btnMnem.innerText = "Hide Words";
    } else {
      mnemEl.innerText = "•••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• ••••";
      mnemEl.classList.add('export-blur');
      btnMnem.innerText = "Show Words";
    }
  }
}

function toggleSolanaExportReveal(field) {
  if (field === 'priv') {
    solanaExportRevealed.priv = !solanaExportRevealed.priv;
    renderSolanaExport();
  } else if (field === 'mnemonic') {
    solanaExportRevealed.mnemonic = !solanaExportRevealed.mnemonic;
    renderSolanaExport();
  }
}

function copySolanaExportField(field, toastMsg) {
  let text = "";
  if (field === 'address') {
    text = (vaultExportData && vaultExportData.solana_address) ? vaultExportData.solana_address : (vaultData ? vaultData.solana_address : "");
  } else if (field === 'priv') {
    text = vaultExportData ? vaultExportData.solana_priv_key_base58 : "";
  } else if (field === 'mnemonic') {
    text = vaultExportData ? (vaultExportData.base_mnemonic || vaultExportData.mnemonic) : "";
  }
  if (text) {
    copyToClipboard(text, toastMsg || "✓ Copied to clipboard!");
  }
}

