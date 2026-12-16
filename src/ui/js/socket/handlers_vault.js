// --- WebSocket Vault, System & Security Handlers ---

function handleInitMessage(data) {
  if (!data) return;
  if (data.authenticated === false) {
    const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
    if (tok) {
      sessionToken = tok;
      try { sessionStorage.setItem('truswap_session_token', sessionToken); } catch (e) {}
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ action: "auth", token: sessionToken }));
        ws.send(JSON.stringify({ action: "req_vault_status", token: sessionToken }));
        ws.send(JSON.stringify({ action: "req_vault_accounts", token: sessionToken }));
        ws.send(JSON.stringify({ action: "req_mempool", token: sessionToken }));
        ws.send(JSON.stringify({ action: "req_swaps_ledger", token: sessionToken }));
        ws.send(JSON.stringify({ action: "req_orderbook", token: sessionToken }));
      }
    } else {
      setTextIfChanged('tru-vault-address', 'Open startup ?init_token= URL to unlock');
      setTextIfChanged('base-wallet-address', 'Open startup ?init_token= URL to unlock');
      setTextIfChanged('solana-wallet-address', 'Open startup ?init_token= URL to unlock');
      if (typeof showToast === 'function' && !window._unauthPromptShown) {
        window._unauthPromptShown = true;
        showToast('Session unauthenticated — open the ?init_token= URL printed at startup', 'error');
      }
    }
  }
  if (!window._accountsInitFetched && typeof fetchAccountsList === 'function') {
    window._accountsInitFetched = true;
    fetchAccountsList();
  }
  const startupOverlay = document.getElementById('app-startup-overlay');
  if (startupOverlay && !startupOverlay.classList.contains('hidden')) {
    startupOverlay.classList.add('hidden');
    setTimeout(() => startupOverlay.remove(), 400);
  }
  try { sessionStorage.setItem('truswap_booted', '1'); } catch (e) {}
  if (data.block_height > 0) {
    latestBlockHeight = Math.max(latestBlockHeight, Number(data.block_height));
    refreshUtxoConfirmations();
  }
  if (data.p2p_peers !== undefined) {
    latestPeerCount = Number(data.p2p_peers) || 0;
  }
  if (data.verified_height !== undefined) {
    latestVerifiedHeight = Number(data.verified_height) || 0;
  }
  if (data.target_height !== undefined) {
    latestTargetHeight = Number(data.target_height) || 0;
  }
  updateHeaderChainDisplay();

  if (data.vault_address) {
    setTextIfChanged('tru-vault-address', data.vault_address);
  }

  const confTru = Number(data.confirmed_atoms) / 1e8;
  const unconfTru = Number(data.unconfirmed_atoms) / 1e8;
  updateTruBalanceDisplay(confTru, unconfTru);
}

function handleVaultMessage(data) {
  if (!data) return;
  if (typeof applyVaultStatus === 'function') {
    applyVaultStatus(data);
  } else {
    const confTru = Number(data.confirmed_tru) || (Number(data.confirmed_atoms) / 1e8) || 0;
    const unconfTru = Number(data.unconfirmed_tru) || (Number(data.unconfirmed_atoms) / 1e8) || 0;
    const totalTru = Number(data.balance_tru) || (confTru + unconfTru);
    const utxos = Array.isArray(data.utxos) ? data.utxos : [];

    vaultData = {
      ...(typeof vaultData !== 'undefined' && vaultData ? vaultData : {}),
      address: data.address || '',
      pubkey: data.pubkey || '',
      balance_atoms: Number(data.balance_atoms) || 0,
      balance_tru: totalTru,
      confirmed_atoms: Number(data.confirmed_atoms) || 0,
      confirmed_tru: confTru,
      unconfirmed_atoms: Number(data.unconfirmed_atoms) || 0,
      unconfirmed_tru: unconfTru,
      base_address: data.base_address || '',
      base_eth_balance: Number(data.base_eth_balance) || 0,
      base_usdc_balance: Number(data.base_usdc_balance) || 0,
      solana_address: data.solana_address || '',
      solana_sol_balance: Number(data.solana_sol_balance) || 0,
      solana_usdc_balance: Number(data.solana_usdc_balance) || 0,
      utxo_count: utxos.length,
      mempool_count: Number(data.mempool_count) || 0,
      utxos,
    };

    updateTruBalanceDisplay(confTru, unconfTru);
    if (typeof updateAvailableBalanceLabel === 'function') updateAvailableBalanceLabel();
    setTextIfChanged('modal-avail-bal', `${confTru.toFixed(8)} TRU`);

    const unconfNote = document.getElementById('modal-unconf-note');
    if (unconfNote) {
      if (unconfTru > 0) {
        unconfNote.style.display = 'inline';
        setTextIfChanged(unconfNote, `(+${unconfTru.toFixed(8)})`);
      } else {
        unconfNote.style.display = 'none';
      }
    }

    if (data.address) {
      setTextIfChanged('tru-vault-address', data.address);
      setTextIfChanged('modal-tru-address', data.address);
    }
    setTextIfChanged('vtab-utxos-label', `UTXOs (${utxos.length})`);
    setTextIfChanged('utxo-tracker-count', `${utxos.length} (${totalTru.toFixed(8)} TRU)`);

    if (typeof renderUtxoTable === 'function') {
      renderUtxoTable(utxos);
    }
  }
}

function handleWithdrawResult(data) {
  const btn = document.getElementById('btn-modal-do-withdraw');
  if (btn) {
    btn.disabled = false;
    btn.innerText = "Broadcast Withdrawal";
  }
  const statusBox = document.getElementById('modal-withdraw-status');
  if (data && data.success) {
    if (statusBox) {
      statusBox.dataset.statusType = 'result';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(0, 230, 118, 0.12)';
      statusBox.style.color = 'var(--accent-green)';
      statusBox.style.border = '1px solid rgba(0, 230, 118, 0.4)';
      statusBox.textContent = '';
      const strong = document.createElement('strong');
      strong.textContent = '✓ Withdrawal Broadcasted';
      statusBox.appendChild(strong);
      statusBox.appendChild(document.createElement('br'));
      const txText = String(data.txid || '');
      const txBtn = document.createElement('button');
      txBtn.type = 'button';
      txBtn.className = 'mecha-mini-btn';
      txBtn.style.marginTop = '4px';
      txBtn.style.fontFamily = 'var(--font-mono)';
      txBtn.style.fontSize = '0.75rem';
      txBtn.style.wordBreak = 'break-all';
      txBtn.style.cursor = 'pointer';
      txBtn.textContent = `TXID: ${txText}`;
      txBtn.addEventListener('click', (e) => {
        if (typeof openTruTxModal === 'function') openTruTxModal(txText, e);
      });
      statusBox.appendChild(txBtn);
      setTimeout(() => {
        try { statusBox.scrollIntoView({ behavior: 'smooth', block: 'nearest' }); } catch (e) {}
      }, 50);
    }
    if (typeof showToast === 'function') showToast(`✓ Withdrawal broadcasted: ${(data.txid || '').slice(0, 12)}...`);
    const destInput = document.getElementById('modal-withdraw-dest');
    const amtInput = document.getElementById('modal-withdraw-amount');
    if (destInput) destInput.value = "";
    if (amtInput) amtInput.value = "";
    if (typeof fetchVaultStatus === 'function') fetchVaultStatus(true);
  } else {
    if (statusBox) {
      statusBox.dataset.statusType = 'tx-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(255, 51, 102, 0.12)';
      statusBox.style.color = 'var(--accent-red)';
      statusBox.style.border = '1px solid rgba(255, 51, 102, 0.4)';
      statusBox.textContent = `Error: ${(data && data.error) || "Withdrawal failed"}`;
    }
  }
}

function handleVaultExportResult(data) {
  if (typeof handleExportSocketResponse === 'function') {
    if (data && data.success) {
      exportKeysData = {
        address: data.address,
        priv_key_hex: data.priv_key_hex,
        priv_key_wif: data.priv_key_wif,
        mnemonic: data.mnemonic,
        base_address: data.base_address,
        base_priv_key_hex: data.base_priv_key_hex,
        base_mnemonic: data.base_mnemonic,
        solana_address: data.solana_address,
        solana_priv_key_base58: data.solana_priv_key_base58,
        active_account_index: data.active_account_index,
        accounts: data.accounts
      };
      handleExportSocketResponse(exportKeysData, null);
      if (data.accounts && typeof renderAccountsList === 'function') {
        renderAccountsList(data.accounts);
      }
    } else {
      handleExportSocketResponse(null, (data && data.error) || "Export failed");
    }
  }
}

function handleQrFrame(data) {
  if (!data || !data.img) return;
  const modal = document.getElementById('qr-scanner-modal');
  const modalVisible = Boolean(modal && modal.style.display !== 'none');
  if (!modalVisible || (typeof _qrState !== 'undefined' && !_qrState.active)) return;
  const streamImg = document.getElementById('qr-camera-stream');
  if (streamImg) {
    streamImg.src = data.img;
    streamImg.style.display = 'block';
  }
  const video = document.getElementById('qr-video');
  if (video) video.style.display = 'none';
  const loadingEl = document.getElementById('qr-loading-overlay');
  if (loadingEl) loadingEl.style.display = 'none';
}

function handleQrScanned(data) {
  if (!data || !data.code) return;
  if (typeof onQrSuccess === 'function') {
    onQrSuccess(data.code);
  }
}

function handleQrError(data) {
  const loadingEl = document.getElementById('qr-loading-overlay');
  if (loadingEl) loadingEl.style.display = 'none';
  const errEl = document.getElementById('qr-error-overlay');
  if (errEl) errEl.style.display = 'flex';
  const errTextEl = document.getElementById('qr-error-text');
  if (errTextEl) {
    errTextEl.textContent = (data && data.error) || 'Native camera unavailable — use Paste or Upload QR Image.';
  }
  if (typeof _qrState !== 'undefined') {
    _qrState.active = false;
  }
}

function handleActionResult(data) {
  if (!data) return;
  const reqId = Number(data.req_id);
  const pending = pendingActionResolvers.get(reqId);
  if (pending) {
    clearTimeout(pending.timer);
    pendingActionResolvers.delete(reqId);
    if (data.success) {
      pending.resolve(data.data !== undefined ? data.data : data);
    } else {
      pending.reject(new Error(data.error || `Action ${pending.action} failed`));
    }
  }
}

