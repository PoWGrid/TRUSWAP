let _isImportingSeed = false;

function resetImportSeedSubmitBtn() {
  _isImportingSeed = false;
  const btn = document.getElementById('btn-import-seed-submit');
  if (btn) {
    btn.disabled = false;
    btn.innerHTML = '<span>✓</span><span>Import &amp; Restore</span>';
  }
}
window.resetImportSeedSubmitBtn = resetImportSeedSubmitBtn;

async function submitImportSeed() {
  if (_isImportingSeed) return;
  const input = document.getElementById('import-seed-input');
  const errBox = document.getElementById('import-seed-error');
  if (!input) return;
  const phrase = typeof normalizeSeedPhraseInput === 'function'
    ? normalizeSeedPhraseInput(input.value)
    : input.value.trim().toLowerCase().split(/\s+/).filter(w => w.length > 0).join(' ');

  const words = phrase ? phrase.split(' ') : [];
  if (words.length !== 12 && words.length !== 24) {
    const errText = `Invalid seed length: phrase has ${words.length} words. It must be exactly 12 or 24 words.`;
    if (errBox) {
      errBox.style.display = 'block';
      errBox.innerText = errText;
    }
    showMiniAlert(errText, "Validation Error", "warning");
    return;
  }

  if (errBox) errBox.style.display = 'none';

  const submitBtn = document.getElementById('btn-import-seed-submit');
  _isImportingSeed = true;
  if (submitBtn) {
    submitBtn.disabled = true;
    submitBtn.innerText = 'Importing...';
  }

  const accountName = String(document.getElementById('import-seed-name')?.value || '').trim();
  const payload = {
    phrase: phrase,
    derivation_index: _selectedImportDerivationIndex
  };
  if (accountName) {
    payload.name = accountName;
  }

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_import_seed',
      payload: payload,
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  } else {
    try {
      const res = await fetch('/api/vault/import_seed', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Session-Token': window.SERVER_SESSION_TOKEN || window.sessionToken || ""
        },
        body: JSON.stringify(payload)
      });
      const data = await res.json();
      if (data.status === 'ok') {
        onSeedImportedSuccess(data);
      } else {
        if (errBox) {
          errBox.style.display = 'block';
          errBox.innerText = data.error || data.message || "Failed to import seed phrase";
        }
      }
    } catch (e) {
      if (errBox) {
        errBox.style.display = 'block';
        errBox.innerText = "Import network error: " + e;
      }
    } finally {
      resetImportSeedSubmitBtn();
    }
  }
}

function onAccountRenamedSuccess(account) {
  if (account) {
    if (_accountsData && _accountsData.length) {
      const match = _accountsData.find(a => a.index === account.index);
      if (match) {
        match.name = account.name;
        renderAccountsList(_accountsData);
      }
    }
    if (account.is_active) {
      const headerName = document.getElementById('header-account-name');
      if (headerName) headerName.innerText = account.name;
    }
    showToast("✓ Renamed account to: " + account.name);
  }
  if (typeof fetchAccountsList === 'function') {
    fetchAccountsList();
  }
}

function onAccountSwitchedSuccess(account) {
  closeAccountManagerModal();
  showToast("✓ Active account switched to " + account.name);
  const headerName = document.getElementById('header-account-name');
  if (headerName) headerName.innerText = account.name;

  if (account && typeof setTextIfChanged === 'function') {
    setTextIfChanged('tru-vault-address', account.address);
    setTextIfChanged('modal-tru-address', account.address);
    setTextIfChanged('base-wallet-address', account.base_address);
    setTextIfChanged('modal-base-address', account.base_address);
    setTextIfChanged('explorer-base-address', account.base_address);
    setTextIfChanged('base-export-addr-val', account.base_address);
    setTextIfChanged('solana-wallet-address', account.solana_address);
    setTextIfChanged('modal-solana-address', account.solana_address);
    setTextIfChanged('explorer-solana-address', account.solana_address);
    setTextIfChanged('solana-export-addr-val', account.solana_address);
  }
  if (typeof exportRevealed !== 'undefined' && exportRevealed) {
    exportRevealed.privhex = false;
    exportRevealed.privwif = false;
    exportRevealed.mnemonic = false;
    exportRevealed.base_priv = false;
  }
  if (typeof baseExportRevealed !== 'undefined' && baseExportRevealed) {
    baseExportRevealed.priv = false;
    baseExportRevealed.mnemonic = false;
  }
  if (typeof solanaExportRevealed !== 'undefined' && solanaExportRevealed) {
    solanaExportRevealed.priv = false;
    solanaExportRevealed.mnemonic = false;
  }
  if (vaultExportData) {
    if (typeof renderVaultExport === 'function') renderVaultExport();
    if (typeof renderBaseExport === 'function') renderBaseExport();
    if (typeof renderSolanaExport === 'function') renderSolanaExport();
  }
  vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;

  if (_accountsData && _accountsData.length) {
    _accountsData.forEach(acc => {
      acc.is_active = (acc.index === account.index);
    });
    renderAccountsList(_accountsData);
  }
  fetchAccountsList();

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_vault_status',
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  }
  if (typeof vaultExportData !== 'undefined') vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;
  if (typeof fetchVaultStatus === 'function') {
    fetchVaultStatus(true);
  }
}

function onSeedImportedSuccess(data) {
  closeImportSeedModal();
  const accName = (data && data.account && data.account.name) ? data.account.name : "Account";
  showToast("✓ Imported " + accName + " successfully!");
  if (data && data.account) {
    onAccountSwitchedSuccess(data.account);
    return;
  }
  if (typeof fetchAccountsList === 'function') {
    fetchAccountsList();
  }
  if (data) {
    const truAddr = data.tru_address;
    const baseAddr = data.base_address;
    if (truAddr) {
      const vAddr = document.getElementById('tru-vault-address');
      if (vAddr) vAddr.innerText = truAddr;
      const mVAddr = document.getElementById('modal-tru-address');
      if (mVAddr) mVAddr.innerText = truAddr;
    }
    if (baseAddr) {
      const bAddr = document.getElementById('base-wallet-address');
      if (bAddr) bAddr.innerText = baseAddr;
      const mBAddr = document.getElementById('modal-base-address');
      if (mBAddr) mBAddr.innerText = baseAddr;
      const expBAddr = document.getElementById('explorer-base-address');
      if (expBAddr) expBAddr.innerText = baseAddr;
    }
  }
  if (typeof vaultExportData !== 'undefined') vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;
  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_vault_status',
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
    window.truswapSocket.send(JSON.stringify({
      action: 'req_vault_accounts',
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  }
}

