// --- Key Export & Seed Phrase ---
async function fetchVaultExport() {
  const container = document.getElementById('export-content-container');
  const errorBox = document.getElementById('export-error-box');
  const loadingBox = document.getElementById('export-loading-box');

  if (vaultExportData) {
    if (loadingBox) loadingBox.style.display = 'none';
    if (container) container.style.display = 'block';
    if (errorBox) errorBox.style.display = 'none';
    renderVaultExport();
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
    errorBox.innerText = "Export error: WebSocket connection is not open";
  }
}

function renderVaultExport() {
  if (!vaultExportData) return;
  const addrEl = document.getElementById('export-addr-val');
  if (addrEl) addrEl.innerText = vaultExportData.address;

  updateExportFieldVisibility('privhex');
  updateExportFieldVisibility('privwif');
  updateExportFieldVisibility('mnemonic');
}

function toggleExportReveal(field) {
  exportRevealed[field] = !exportRevealed[field];
  updateExportFieldVisibility(field);
}

function updateExportFieldVisibility(field) {
  if (!vaultExportData) return;
  const isRevealed = exportRevealed[field];
  const valEl = document.getElementById(`export-${field}-val`);
  const btn = document.getElementById(`btn-toggle-${field}`);

  if (valEl) {
    if (isRevealed) {
      if (field === 'privhex') valEl.innerText = vaultExportData.priv_key_hex;
      else if (field === 'privwif') valEl.innerText = vaultExportData.priv_key_wif;
      else if (field === 'mnemonic') valEl.innerText = vaultExportData.mnemonic;
      else if (field === 'base_priv') valEl.innerText = vaultExportData.base_priv_key_hex;
      valEl.classList.remove('export-blur');
    } else {
      let placeholder = '';
      if (field === 'privhex') {
        placeholder = '••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••';
      } else if (field === 'privwif') {
        placeholder = '••••••••••••••••••••••••••••••••••••••••••••••••••••';
      } else if (field === 'mnemonic') {
        placeholder = '•••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• •••• ••••';
      } else if (field === 'base_priv') {
        placeholder = '••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••••';
      }
      valEl.innerText = placeholder;
      valEl.classList.add('export-blur');
    }
  }
  if (btn) {
    if (field === 'mnemonic') {
      btn.innerText = isRevealed ? 'Hide Words' : 'Show Words';
    } else {
      btn.innerText = isRevealed ? 'Hide' : 'Show';
    }
  }
}

function copyExportField(field, msg) {
  if (!vaultExportData) return;
  let text = '';
  if (field === 'address') text = vaultExportData.address;
  else if (field === 'privhex') text = vaultExportData.priv_key_hex;
  else if (field === 'privwif') text = vaultExportData.priv_key_wif;
  else if (field === 'mnemonic') text = vaultExportData.mnemonic;
  else if (field === 'base_address') text = vaultExportData.base_address;
  else if (field === 'base_priv') text = vaultExportData.base_priv_key_hex;

  if (text) {
    copyToClipboard(text, msg);
  }
}

// --- QR Code Rendering ---
function renderVaultQrCode(force = false) {
  const addr = (vaultData && vaultData.address) ? vaultData.address : (document.getElementById('tru-vault-address') ? document.getElementById('tru-vault-address').innerText : '');
  if (!addr || addr.includes('Detecting') || addr.includes('Loading')) return;
  const container = document.getElementById('vault-qrcode');
  if (!container) return;

  if (!force && qrRenderedForAddr === addr && container.querySelector('canvas')) {
    const cv = container.querySelector('canvas');
    if (cv) cv.style.setProperty('display', 'block', 'important');
    return;
  }

  container.innerHTML = "";

  if (window.QRCode) {
    try {
      new QRCode(container, {
        text: addr,
        width: 240,
        height: 240,
        colorDark: "#07090e",
        colorLight: "#ffffff",
        correctLevel: QRCode.CorrectLevel.M
      });
      qrRenderedForAddr = addr;
      const cv = container.querySelector('canvas');
      if (cv) cv.style.setProperty('display', 'block', 'important');
      setTimeout(() => {
        const cv = container.querySelector('canvas');
        if (cv) cv.style.setProperty('display', 'block', 'important');
      }, 30);
    } catch (e) {
      console.warn("TRU QRCode error:", e);
    }
  }
}

