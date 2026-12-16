// --- Base Key Export ---
async function fetchBaseExport() {
  const container = document.getElementById('base-export-content-container');
  const errorBox = document.getElementById('base-export-error-box');
  const loadingBox = document.getElementById('base-export-loading-box');

  if (vaultExportData && vaultExportData.base_priv_key_hex) {
    if (loadingBox) loadingBox.style.display = 'none';
    if (container) container.style.display = 'block';
    if (errorBox) errorBox.style.display = 'none';
    renderBaseExport();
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
    errorBox.innerText = "Base export error: WebSocket connection is not open";
  }
}

function renderBaseExport() {
  if (!vaultExportData) return;
  const baseAddrEl = document.getElementById('base-export-addr-val');
  if (baseAddrEl) baseAddrEl.innerText = vaultExportData.base_address || (vaultData ? vaultData.base_address : 'N/A');

  const privEl = document.getElementById('base-export-priv-val');
  const btn = document.getElementById('btn-toggle-base-priv-modal');
  if (privEl && btn) {
    if (baseExportRevealed.priv) {
      privEl.innerText = vaultExportData.base_priv_key_hex;
      privEl.classList.remove('export-blur');
      btn.innerText = "Hide";
    } else {
      privEl.innerText = "••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••";
      privEl.classList.add('export-blur');
      btn.innerText = "Show";
    }
  }

  const mnemEl = document.getElementById('base-export-mnemonic-val');
  const btnMnem = document.getElementById('btn-toggle-base-mnemonic');
  if (mnemEl && btnMnem) {
    if (baseExportRevealed.mnemonic) {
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

function toggleBaseExportReveal(field) {
  if (field === 'priv') {
    baseExportRevealed.priv = !baseExportRevealed.priv;
    renderBaseExport();
  } else if (field === 'mnemonic') {
    baseExportRevealed.mnemonic = !baseExportRevealed.mnemonic;
    renderBaseExport();
  }
}

function copyBaseExportField(field, toastMsg) {
  let text = "";
  if (field === 'address') {
    text = (vaultExportData && vaultExportData.base_address) ? vaultExportData.base_address : (vaultData ? vaultData.base_address : "");
  } else if (field === 'priv') {
    text = vaultExportData ? vaultExportData.base_priv_key_hex : "";
  } else if (field === 'mnemonic') {
    text = vaultExportData ? (vaultExportData.base_mnemonic || vaultExportData.mnemonic) : "";
  }
  if (text) {
    copyToClipboard(text, toastMsg || "✓ Copied to clipboard!");
  }
}

