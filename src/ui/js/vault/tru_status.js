// --- TRU Vault & UTXO Management ---
let vaultExportData = null;
let _lastHwSecurityStatus = "";
let _lastCipherStatus = "";
let _lastRamLockStatus = "";
let _lastAntiDumpStatus = "";
let _lastTpmWarning = "";

function applyVaultStatus(data) {
  if (!data) return;
  vaultData = {
    ...(typeof vaultData !== 'undefined' && vaultData ? vaultData : {}),
    ...data
  };

  const unconfirmedTru = data.unconfirmed_tru !== undefined ? data.unconfirmed_tru : ((data.unconfirmed_atoms || 0) / 1e8);
  const confirmedTru = data.confirmed_tru !== undefined ? data.confirmed_tru : (data.confirmed_atoms !== undefined ? data.confirmed_atoms / 1e8 : (data.balance_tru || 0));
  const totalTru = data.balance_tru !== undefined ? data.balance_tru : (confirmedTru + unconfirmedTru);
  const truFormatted = totalTru.toFixed(8);
  const utxos = Array.isArray(data.utxos) ? data.utxos : [];

  updateTruBalanceDisplay(confirmedTru, unconfirmedTru);
  if (typeof updateAvailableBalanceLabel === 'function') updateAvailableBalanceLabel();
  const allocatedTru = Number(data.allocated_tru_atoms || 0) / 1e8;
  const spendableTru = Math.max(0, confirmedTru - allocatedTru);
  setTextIfChanged('modal-avail-bal', `${spendableTru.toFixed(8)} TRU`);
  const unconfNote = document.getElementById('modal-unconf-note');
  if (unconfNote) {
    const notes = [];
    if (allocatedTru > 0) notes.push(`Locked: ${allocatedTru.toFixed(8)}`);
    if (unconfirmedTru > 0) notes.push(`+${unconfirmedTru.toFixed(8)} unconf`);
    if (notes.length > 0) {
      unconfNote.style.display = 'inline';
      setTextIfChanged(unconfNote, `(${notes.join(', ')})`);
    } else {
      unconfNote.style.display = 'none';
    }
  }
  setTextIfChanged('tru-vault-address', data.address || "");
  setTextIfChanged('modal-tru-address', data.address || "");
  setTextIfChanged('vtab-utxos-label', `UTXOs (${utxos.length})`);
  setTextIfChanged('utxo-tracker-count', `${utxos.length} (${truFormatted} TRU)`);

  renderUtxoTable(utxos);

  if (typeof updateNetworksFromVaultStatus === 'function') {
    updateNetworksFromVaultStatus(data);
  } else {
    if (data.chain_id) BASE_CHAIN_ID = data.chain_id;
    if (data.explorer_url) BASE_EXPLORER_URL = data.explorer_url;
    if (data.network_name) BASE_NETWORK_NAME = data.network_name;
    if (typeof data.is_testnet === 'boolean') IS_TESTNET = data.is_testnet;
    if (data.base_htlc_contract) BASE_HTLC_ADDR = data.base_htlc_contract;
    if (data.base_usdc_contract) BASE_USDC_ADDR = data.base_usdc_contract;
  }
  if (data.relay_node_url) RELAY_NODE_URL = data.relay_node_url;

  // Update dynamic network badges and labels if present
  const netBadge = document.getElementById('base-network-info');
  if (netBadge) setTextIfChanged(netBadge, IS_TESTNET ? 'Base Sepolia (84532)' : 'Base (8453)');

  const vaultNetBadge = document.getElementById('base-vault-network-badge');
  if (vaultNetBadge) {
    if (IS_TESTNET) {
      vaultNetBadge.style.display = 'inline-block';
      vaultNetBadge.style.background = 'rgba(234, 179, 8, 0.15)';
      vaultNetBadge.style.border = '1px solid rgba(234, 179, 8, 0.4)';
      vaultNetBadge.style.color = '#facc15';
      setTextIfChanged(vaultNetBadge, 'SEPOLIA (84532)');
    } else {
      vaultNetBadge.style.display = 'none';
    }
  }

  const solanaNetBadge = document.getElementById('solana-vault-network-badge');
  if (solanaNetBadge) {
    if (IS_TESTNET) {
      solanaNetBadge.style.display = 'inline-block';
      solanaNetBadge.style.background = 'rgba(234, 179, 8, 0.15)';
      solanaNetBadge.style.border = '1px solid rgba(234, 179, 8, 0.4)';
      solanaNetBadge.style.color = '#facc15';
      setTextIfChanged(solanaNetBadge, 'DEVNET');
    } else {
      solanaNetBadge.style.display = 'none';
    }
  }

  const solNetInfo = document.getElementById('solana-network-info');
  if (solNetInfo) setTextIfChanged(solNetInfo, IS_TESTNET ? 'Solana Devnet' : 'Solana Mainnet-Beta');
  const solDepNet = document.getElementById('solana-deposit-net-label');
  if (solDepNet) setTextIfChanged(solDepNet, IS_TESTNET ? 'Devnet Base58' : 'Solana Base58');
  const solDepUsdc = document.getElementById('solana-deposit-usdc-label');
  if (solDepUsdc) setTextIfChanged(solDepUsdc, IS_TESTNET ? 'Devnet SPL-USDC' : 'Solana SPL-USDC');

  if (data.hw_security_status) {
    _lastHwSecurityStatus = data.hw_security_status;
    const tierEl = document.getElementById('sc-hw-tier-desc');
    if (tierEl) {
      tierEl.innerText = data.hw_security_status;
    }
  }

  if (data.cipher_status) {
    _lastCipherStatus = data.cipher_status;
    const cipherEl = document.getElementById('sc-cipher-desc');
    if (cipherEl) {
      cipherEl.innerText = data.cipher_status;
    }
  }

  if (data.ram_lock_status) {
    _lastRamLockStatus = data.ram_lock_status;
    const ramLockEl = document.getElementById('sc-ram-lock-desc');
    if (ramLockEl) {
      ramLockEl.innerText = data.ram_lock_status;
    }
  }

  if (data.anti_dump_status) {
    _lastAntiDumpStatus = data.anti_dump_status;
    const antiDumpEl = document.getElementById('sc-anti-dump-desc');
    if (antiDumpEl) {
      antiDumpEl.innerText = data.anti_dump_status;
    }
  }

  const tpmWarnEl = document.getElementById('sc-tpm-warning');
  _lastTpmWarning = data.tpm_warning || "";
  if (tpmWarnEl) {
    if (data.tpm_warning) {
      tpmWarnEl.style.display = 'block';
      tpmWarnEl.innerText = data.tpm_warning;
    } else {
      tpmWarnEl.style.display = 'none';
    }
  }

  const truDepNet = document.getElementById('tru-deposit-net-label');
  if (truDepNet) setTextIfChanged(truDepNet, IS_TESTNET ? 'Testnet' : 'Mainnet');
  const depNet = document.getElementById('base-deposit-net-label');
  if (depNet) setTextIfChanged(depNet, IS_TESTNET ? 'Base Sepolia EVM' : `${BASE_NETWORK_NAME} EVM`);
  const baseExpLbl = document.getElementById('base-explorer-link-label');
  if (baseExpLbl) setTextIfChanged(baseExpLbl, IS_TESTNET ? 'Base Sepolia Explorer ↗' : 'Base Explorer ↗');
  const depUsdc = document.getElementById('base-deposit-usdc-label');
  if (depUsdc) setTextIfChanged(depUsdc, IS_TESTNET ? 'Sepolia USDC' : `${BASE_NETWORK_NAME} USDC`);
  const depEth = document.getElementById('base-deposit-eth-label');
  if (depEth) setTextIfChanged(depEth, IS_TESTNET ? 'Sepolia ETH' : 'Base ETH');
  const footNet = document.getElementById('base-footer-net-name');
  if (footNet) setTextIfChanged(footNet, IS_TESTNET ? 'Base Sepolia' : BASE_NETWORK_NAME);

  const htlcContractEl = document.getElementById('explorer-htlc-address');
  if (htlcContractEl) setTextIfChanged(htlcContractEl, BASE_HTLC_ADDR);
  const htlcLink = document.getElementById('link-basescan-htlc');
  if (htlcLink) htlcLink.href = `${BASE_EXPLORER_URL}/address/${BASE_HTLC_ADDR}`;

  const usdcContractEl = document.getElementById('explorer-usdc-address');
  if (usdcContractEl) setTextIfChanged(usdcContractEl, BASE_USDC_ADDR);
  const usdcLink = document.getElementById('link-basescan-usdc');
  if (usdcLink) usdcLink.href = `${BASE_EXPLORER_URL}/token/${BASE_USDC_ADDR}`;

  // Base Vault UI elements
  if (data.base_address) {
    setTextIfChanged('base-wallet-address', data.base_address);
    setTextIfChanged('modal-base-address', data.base_address);
    setTextIfChanged('explorer-base-address', data.base_address);
    setTextIfChanged('base-export-addr-val', data.base_address);
    const linkBaseScan = document.getElementById('link-basescan-addr');
    if (linkBaseScan) linkBaseScan.href = `${BASE_EXPLORER_URL}/address/${data.base_address}`;
    const linkCardExplorer = document.getElementById('link-base-card-explorer');
    if (linkCardExplorer) {
      linkCardExplorer.href = `${BASE_EXPLORER_URL}/address/${data.base_address}`;
      const span = linkCardExplorer.querySelector('span');
      if (span) setTextIfChanged(span, IS_TESTNET ? 'Base Sepolia Explorer ↗' : 'Base Explorer ↗');
    }
  }

  // Solana Vault UI elements
  if (data.solana_address) {
    setTextIfChanged('solana-wallet-address', data.solana_address);
    setTextIfChanged('modal-solana-address', data.solana_address);
    setTextIfChanged('explorer-solana-address', data.solana_address);
    setTextIfChanged('solana-export-addr-val', data.solana_address);
    const solCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
    const solAddrUrl = typeof getExplorerAddressUrl === 'function'
      ? getExplorerAddressUrl(true, data.solana_address)
      : `https://explorer.solana.com/address/${data.solana_address}${solCluster}`;
    const linkSolanaCard = document.getElementById('link-solana-card-explorer');
    if (linkSolanaCard) {
      linkSolanaCard.href = solAddrUrl;
      const span = linkSolanaCard.querySelector('span');
      if (span) setTextIfChanged(span, IS_TESTNET ? 'Solana Devnet Explorer ↗' : 'Solana Explorer ↗');
    }
    const linkSolscanAddr = document.getElementById('link-solscan-addr');
    if (linkSolscanAddr) {
      linkSolscanAddr.href = solAddrUrl;
    }
  }

  // Solana Program & Mint UI elements (from centralized config)
  const solHtlc = data.solana_htlc_program_id || (typeof ACTIVE_NETWORK !== 'undefined' ? ACTIVE_NETWORK.solanaHtlcProgramId : '');
  const solUsdc = data.solana_usdc_mint || (typeof ACTIVE_NETWORK !== 'undefined' ? ACTIVE_NETWORK.solanaUsdcMint : '');
  const solFallbackCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
  if (solHtlc) {
    setTextIfChanged('explorer-solana-htlc', solHtlc);
    const solHtlcLink = document.getElementById('link-solscan-htlc');
    if (solHtlcLink) solHtlcLink.href = typeof getExplorerAddressUrl === 'function' ? getExplorerAddressUrl(true, solHtlc) : `https://explorer.solana.com/address/${solHtlc}${solFallbackCluster}`;
  }
  if (solUsdc) {
    setTextIfChanged('explorer-solana-usdc', solUsdc);
    const solUsdcLink = document.getElementById('link-solscan-usdc');
    if (solUsdcLink) solUsdcLink.href = typeof getExplorerUsdcUrl === 'function' ? getExplorerUsdcUrl(true) : `https://explorer.solana.com/address/${solUsdc}${solFallbackCluster}`;
  }
  const formatUsdcAmount = (v, maxDecimals = 4) => {
    const n = Number(v || 0);
    if (n <= 0) return "0.00";
    const floored = floorDecimals(n, maxDecimals);
    return Math.abs(floored * 100 - Math.round(floored * 100)) < 1e-6 ? floored.toFixed(2) : floored.toString();
  };
  const usdcBal = data.base_usdc_balance !== undefined ? data.base_usdc_balance : 0;
  const allocBaseUsdc = Number(data.allocated_base_usdc || 0);
  const spendableBaseUsdc = Math.max(0, usdcBal - allocBaseUsdc);
  const ethBal = data.base_eth_balance !== undefined ? data.base_eth_balance : 0;
  const reservedBaseEth = Number(data.reserved_base_eth || 0);
  const spendableBaseEth = Math.max(0, ethBal - reservedBaseEth);
  setTextIfChanged('base-usdc-balance', floorDecimals(usdcBal, 2).toFixed(2));
  setTextIfChanged('modal-base-usdc-avail', formatUsdcAmount(spendableBaseUsdc, 4));
  setTextIfChanged('base-eth-balance', `${floorDecimals(ethBal, 6).toFixed(6)} ETH`);
  setTextIfChanged('modal-base-eth-avail', floorDecimals(spendableBaseEth, 6).toFixed(6));
  const activeAsset = typeof baseWithdrawAsset !== 'undefined' ? baseWithdrawAsset : 'USDC';
  setTextIfChanged('base-modal-avail-bal', activeAsset === 'USDC'
    ? `${formatUsdcAmount(spendableBaseUsdc, 6)} USDC${allocBaseUsdc > 0 ? ` (Locked: ${formatUsdcAmount(allocBaseUsdc, 4)})` : ''}`
    : `${floorDecimals(spendableBaseEth, 6).toFixed(6)} ETH${reservedBaseEth > 0 ? ` (Reserved: ${floorDecimals(reservedBaseEth, 6).toFixed(6)})` : ''}`);

  const basePendingUsdc = Number(data.base_pending_usdc || 0);
  const basePendingPill = document.getElementById('base-pending-pill');
  if (basePendingPill) {
    basePendingPill.style.display = basePendingUsdc > 0 ? 'inline-flex' : 'none';
    setTextIfChanged('base-pending-pill-val', `${formatUsdcAmount(basePendingUsdc, 4)} USDC`);
  }
  const basePendingBox = document.getElementById('base-pending-recovery-box');
  if (basePendingBox) {
    basePendingBox.style.display = basePendingUsdc > 0 ? 'block' : 'none';
    setTextIfChanged('base-pending-usdc-amt', `${formatUsdcAmount(basePendingUsdc, 6)} USDC`);
  }

  const solUsdcBal = data.solana_usdc_balance !== undefined ? data.solana_usdc_balance : 0;
  const allocSolUsdc = Number(data.allocated_solana_usdc || 0);
  const spendableSolUsdc = Math.max(0, solUsdcBal - allocSolUsdc);
  const solBal = data.solana_sol_balance !== undefined ? data.solana_sol_balance : 0;
  const reservedSol = Number(data.reserved_solana_sol || 0);
  const spendableSol = Math.max(0, solBal - reservedSol);
  setTextIfChanged('solana-usdc-balance', floorDecimals(solUsdcBal, 2).toFixed(2));
  setTextIfChanged('modal-solana-usdc-avail', formatUsdcAmount(spendableSolUsdc, 4));
  setTextIfChanged('solana-sol-balance', `${floorDecimals(solBal, 6).toFixed(6)} SOL`);
  setTextIfChanged('modal-solana-sol-avail', floorDecimals(spendableSol, 6).toFixed(6));
  const activeSolAsset = typeof solanaWithdrawAsset !== 'undefined' ? solanaWithdrawAsset : 'USDC';
  setTextIfChanged('solana-modal-avail-bal', activeSolAsset === 'USDC'
    ? `${formatUsdcAmount(spendableSolUsdc, 6)} USDC${allocSolUsdc > 0 ? ` (Locked: ${formatUsdcAmount(allocSolUsdc, 4)})` : ''}`
    : `${floorDecimals(spendableSol, 6).toFixed(6)} SOL${reservedSol > 0 ? ` (Reserved: ${floorDecimals(reservedSol, 6).toFixed(6)})` : ''}`);

  const modal = document.getElementById('vault-modal');
  if (modal && modal.classList.contains('open')) {
    const depPane = document.getElementById('vtab-pane-deposit');
    if (depPane && depPane.classList.contains('active')) {
      renderVaultQrCode();
    }
  }

  const baseModal = document.getElementById('base-vault-modal');
  if (baseModal && baseModal.classList.contains('open')) {
    const bDepPane = document.getElementById('btab-pane-deposit');
    if (bDepPane && bDepPane.classList.contains('active')) {
      renderBaseQrCode();
    }
    const bExpPane = document.getElementById('btab-pane-export');
    if (bExpPane && bExpPane.classList.contains('active')) {
      renderBaseExport();
    }
  }

  const solanaModal = document.getElementById('solana-vault-modal');
  if (solanaModal && solanaModal.classList.contains('open')) {
    const sDepPane = document.getElementById('stab-pane-deposit');
    if (sDepPane && sDepPane.classList.contains('active')) {
      renderSolanaQrCode();
    }
    const sExpPane = document.getElementById('stab-pane-export');
    if (sExpPane && sExpPane.classList.contains('active')) {
      renderSolanaExport();
    }
  }

  if (typeof updateTradeButtonText === 'function') {
    updateTradeButtonText();
  }
}
window.applyVaultStatus = applyVaultStatus;

function fetchVaultStatus(force = false) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    const tok = window.SERVER_SESSION_TOKEN || window.sessionToken || (typeof sessionToken !== 'undefined' ? sessionToken : '') || '';
    ws.send(JSON.stringify({ action: "req_vault_status", token: tok }));
    ws.send(JSON.stringify({ action: "req_mempool", token: tok }));
    ws.send(JSON.stringify({ action: "req_swaps_ledger", token: tok }));
  }
}
window.fetchVaultStatus = fetchVaultStatus;

let lastUtxosSig = "";
