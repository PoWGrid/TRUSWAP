async function postAccountHttpAction(url, body, fallbackError, networkErrorMsg) {
  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Session-Token': window.SERVER_SESSION_TOKEN || window.sessionToken || ""
      },
      body: JSON.stringify(body)
    });
    let data = null;
    try {
      data = await res.json();
    } catch (_) {}
    if (res.ok && data && data.status === 'ok') {
      return data;
    }
    const errMsg = (data && (data.error || data.message)) || `${fallbackError} (HTTP ${res.status})`;
    showMiniAlert(errMsg, "Error", "error");
    return null;
  } catch (e) {
    console.error(networkErrorMsg + ":", e);
    showMiniAlert(networkErrorMsg, "Error", "error");
    return null;
  }
}

async function renameAccountPrompt(index, currentName) {
  const newName = await showMiniPrompt(
    "Enter a new label for this account:",
    currentName || "",
    "Rename Account",
    "Account label"
  );
  if (newName === null) return;
  const trimmed = newName.trim();
  if (!trimmed || trimmed === currentName) return;

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_rename_account',
      payload: { index: index, name: trimmed },
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  } else {
    const data = await postAccountHttpAction(
      '/api/vault/accounts/rename',
      { index: index, name: trimmed },
      "Failed to rename account",
      "Network error while renaming account"
    );
    if (data) {
      if (data.account) {
        onAccountRenamedSuccess(data.account);
      } else {
        fetchAccountsList();
        showToast("✓ Renamed account to: " + trimmed);
      }
    }
  }
}

let _pendingSwitchPrevIndex = undefined;

function revertOptimisticAccountSwitch(errMsg) {
  if (_accountsData && _pendingSwitchPrevIndex !== undefined) {
    _accountsData.forEach(acc => {
      acc.is_active = (acc.index === _pendingSwitchPrevIndex);
    });
    if (typeof renderAccountsList === 'function') renderAccountsList(_accountsData);
  }
  _pendingSwitchPrevIndex = undefined;
  if (typeof fetchAccountsList === 'function') fetchAccountsList();
  if (typeof fetchVaultStatus === 'function') fetchVaultStatus(true);
  if (typeof showMiniAlert === 'function') {
    showMiniAlert(errMsg || "Failed to switch account", "Error", "error");
  }
}

async function switchAccount(index) {
  const prevActiveAcc = (_accountsData || []).find(a => a.is_active);
  _pendingSwitchPrevIndex = prevActiveAcc ? prevActiveAcc.index : undefined;

  // Optimistically switch active card outline, active badge, and wallet addresses immediately
  const targetAcc = (_accountsData || []).find(a => a.index === index);
  if (targetAcc) {
    _accountsData.forEach(acc => {
      acc.is_active = (acc.index === index);
    });
    renderAccountsList(_accountsData);

    if (typeof setTextIfChanged === 'function') {
      setTextIfChanged('tru-vault-address', targetAcc.address);
      setTextIfChanged('modal-tru-address', targetAcc.address);
      setTextIfChanged('base-wallet-address', targetAcc.base_address);
      setTextIfChanged('modal-base-address', targetAcc.base_address);
      setTextIfChanged('explorer-base-address', targetAcc.base_address);
      setTextIfChanged('base-export-addr-val', targetAcc.base_address);
      setTextIfChanged('solana-wallet-address', targetAcc.solana_address);
      setTextIfChanged('modal-solana-address', targetAcc.solana_address);
      setTextIfChanged('explorer-solana-address', targetAcc.solana_address);
      setTextIfChanged('solana-export-addr-val', targetAcc.solana_address);

      setTextIfChanged('tru-balance', '...');
      setTextIfChanged('base-usdc-balance', '...');
      setTextIfChanged('base-eth-balance', '...');
      setTextIfChanged('solana-usdc-balance', '...');
      setTextIfChanged('solana-sol-balance', '...');
      setTextIfChanged('modal-avail-bal', '...');
      setTextIfChanged('modal-base-usdc-avail', '...');
      setTextIfChanged('modal-base-eth-avail', '...');
      setTextIfChanged('base-modal-avail-bal', '...');
      setTextIfChanged('modal-solana-usdc-avail', '...');
      setTextIfChanged('modal-solana-sol-avail', '...');
      setTextIfChanged('solana-modal-avail-bal', '...');
      const unconfNote = document.getElementById('modal-unconf-note');
      if (unconfNote) {
        unconfNote.style.display = 'none';
        setTextIfChanged(unconfNote, '');
      }
    }
  }

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_switch_account',
      payload: { index: index },
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  } else {
    try {
      const res = await fetch('/api/vault/accounts/switch', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Session-Token': window.SERVER_SESSION_TOKEN || window.sessionToken || ""
        },
        body: JSON.stringify({ index: index })
      });
      let data = null;
      try {
        data = await res.json();
      } catch (_) {}
      if (res.ok && data && data.status === 'ok') {
        _pendingSwitchPrevIndex = undefined;
        onAccountSwitchedSuccess(data.account);
      } else {
        const errMsg = (data && (data.error || data.message)) || `Failed to switch account (HTTP ${res.status})`;
        revertOptimisticAccountSwitch(errMsg);
      }
    } catch (e) {
      console.error("Failed to switch account:", e);
      revertOptimisticAccountSwitch("Network error while switching account");
    }
  }
}

async function createNewAccountPrompt() {
  const existingNames = new Set((_accountsData || []).map(a => String(a.name || '').trim().toLowerCase()));
  let nextNum = 1;
  while (existingNames.has(`account ${nextNum}`)) {
    nextNum++;
  }
  const name = await showMiniPrompt(
    "Enter a label for the new account (e.g. Trading, Savings):",
    "Account " + nextNum,
    "Create New Account",
    "Account label"
  );
  if (name === null) return;
  const trimmed = name.trim();
  if (!trimmed) return;

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_create_account',
      payload: { name: trimmed },
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  } else {
    const data = await postAccountHttpAction(
      '/api/vault/accounts/create',
      { name: trimmed },
      "Failed to create account",
      "Network error while creating account"
    );
    if (data && data.account) {
      fetchAccountsList();
      showToast("✓ Created account: " + data.account.name);
    }
  }
}

