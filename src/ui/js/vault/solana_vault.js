// --- Solana Vault & Modal Management (Mirroring Base & TRU) ---
let solanaWithdrawAsset = 'USDC';
let solanaQrRenderedForAddr = '';
let solanaExportRevealed = { priv: false, mnemonic: false };

function openSolanaModal(tab = 'deposit') {
  document.body.classList.add('modal-open');
  const modal = document.getElementById('solana-vault-modal');
  if (modal) modal.classList.add('open');
  switchSolanaTab(tab);
  fetchVaultStatus(true);
}

function closeSolanaModal() {
  if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
  document.body.classList.remove('modal-open');
  const modal = document.getElementById('solana-vault-modal');
  if (modal) modal.classList.remove('open');
  const statusBox = document.getElementById('solana-withdraw-status');
  if (statusBox) statusBox.style.display = 'none';
  solanaExportRevealed.priv = false;
  solanaExportRevealed.mnemonic = false;
  if (vaultExportData) renderSolanaExport();
  vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;
}

function switchSolanaTab(tab) {
  const tabs = ['deposit', 'withdraw', 'explorer', 'export'];
  tabs.forEach(t => {
    const btn = document.getElementById(`stab-btn-${t}`);
    const pane = document.getElementById(`stab-pane-${t}`);
    if (btn) btn.classList.toggle('active', t === tab);
    if (pane) pane.classList.toggle('active', t === tab);
  });

  if (tab !== 'export') {
    solanaExportRevealed.priv = false;
    solanaExportRevealed.mnemonic = false;
    if (vaultExportData && typeof renderSolanaExport === 'function') renderSolanaExport();
    vaultExportData = null;
    if (typeof exportKeysData !== 'undefined') exportKeysData = null;
  }
  if (tab === 'deposit') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    setTimeout(() => renderSolanaQrCode(true), 50);
  } else if (tab === 'withdraw') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    validateSolanaWithdrawInput();
  } else if (tab === 'explorer') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    const addr = (vaultData && vaultData.solana_address) ? vaultData.solana_address : (document.getElementById('solana-wallet-address') ? document.getElementById('solana-wallet-address').innerText : '');
    setTextIfChanged('explorer-solana-address', addr || 'Loading...');
    const link = document.getElementById('link-solscan-addr');
    const solCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
    if (link && addr && !addr.includes('Detecting') && !addr.includes('Loading')) {
      link.href = typeof getExplorerAddressUrl === 'function' ? getExplorerAddressUrl(true, addr) : `https://explorer.solana.com/address/${addr}${solCluster}`;
    }
    const solHtlc = typeof getActiveHtlcAddress === 'function' ? getActiveHtlcAddress(true) : '';
    const solUsdc = typeof getActiveUsdcAddress === 'function' ? getActiveUsdcAddress(true) : '';
    if (solHtlc) {
      setTextIfChanged('explorer-solana-htlc', solHtlc);
      const htlcLink = document.getElementById('link-solscan-htlc');
      if (htlcLink) htlcLink.href = typeof getExplorerAddressUrl === 'function' ? getExplorerAddressUrl(true, solHtlc) : `https://explorer.solana.com/address/${solHtlc}${solCluster}`;
    }
    if (solUsdc) {
      setTextIfChanged('explorer-solana-usdc', solUsdc);
      const usdcLink = document.getElementById('link-solscan-usdc');
      if (usdcLink) usdcLink.href = typeof getExplorerUsdcUrl === 'function' ? getExplorerUsdcUrl(true) : `https://explorer.solana.com/address/${solUsdc}${solCluster}`;
    }
  } else if (tab === 'export') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(true);
    fetchSolanaExport();
  }
}

function renderSolanaQrCode(force = false) {
  const addr = (vaultData && vaultData.solana_address) ? vaultData.solana_address : (document.getElementById('solana-wallet-address') ? document.getElementById('solana-wallet-address').innerText : '');
  if (!addr || addr.includes('Detecting') || addr.includes('Loading')) return;
  const container = document.getElementById('solana-vault-qrcode');
  if (!container) return;

  if (!force && solanaQrRenderedForAddr === addr && container.querySelector('canvas')) {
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
      solanaQrRenderedForAddr = addr;
      const cv = container.querySelector('canvas');
      if (cv) cv.style.setProperty('display', 'block', 'important');
      setTimeout(() => {
        const cv = container.querySelector('canvas');
        if (cv) cv.style.setProperty('display', 'block', 'important');
      }, 30);
    } catch (e) {
      console.warn("Solana QRCode error:", e);
    }
  }
}

function getSpendableSolanaUsdc() {
  if (!vaultData) return 0;
  return Math.max(0, (vaultData.solana_usdc_balance || 0) - Number(vaultData.allocated_solana_usdc || 0));
}

function setSolanaWithdrawAsset(asset) {
  solanaWithdrawAsset = asset;
  const btnUsdc = document.getElementById('btn-solana-asset-usdc');
  const btnSol = document.getElementById('btn-solana-asset-sol');
  const label = document.getElementById('solana-withdraw-asset-label');
  const adorn = document.getElementById('solana-withdraw-adornment');
  const availLabel = document.getElementById('solana-modal-avail-bal');

  if (btnUsdc) btnUsdc.classList.toggle('highlight', asset === 'USDC');
  if (btnSol) btnSol.classList.toggle('highlight', asset === 'SOL');
  if (label) label.innerText = asset;
  if (adorn) adorn.innerText = asset;

  const usdcBal = getSpendableSolanaUsdc();
  const allocSolUsdc = Number(vaultData?.allocated_solana_usdc || 0);
  const reservedSol = Number(vaultData?.reserved_solana_sol || 0);
  const solBal = vaultData ? Math.max(0, (vaultData.solana_sol_balance || 0) - reservedSol) : 0;
  if (availLabel) {
    availLabel.innerText = asset === 'USDC'
      ? `${usdcBal > 0 ? (usdcBal % 1 === 0 ? usdcBal.toFixed(2) : floorDecimals(usdcBal, 6).toString()) : "0.00"} USDC${allocSolUsdc > 0 ? ` (Locked: ${floorDecimals(allocSolUsdc, 4)})` : ''}`
      : `${floorDecimals(solBal, 6).toFixed(6)} SOL${reservedSol > 0 ? ` (Reserved: ${floorDecimals(reservedSol, 6).toFixed(6)})` : ''}`;
  }

  const inp = document.getElementById('solana-withdraw-amount');
  if (inp) inp.value = '';
  validateSolanaWithdrawInput();
}

function getSolanaWithdrawFeeToDeduct(reservedSol) {
  const estFee = Number(vaultData?.estimated_sol_transfer_fee || 0);
  // When active swaps reserve SOL, include full adaptive priority-fee headroom so backend
  // check_withdraw_against_allocation never rejects MAX withdrawals. When reservedSol == 0,
  // subtracting 0.000005 lets transfers.rs clamp cleanly to 100% sweep without rent-exempt dust.
  return reservedSol > 0 ? Math.max(0.00003, estFee) : 0.000005;
}

function setSolanaWithdrawPercent(pct) {
  if (pct >= 1.0) {
    setSolanaWithdrawMax();
    return;
  }
  const amtInput = document.getElementById('solana-withdraw-amount');
  if (!amtInput || !vaultData) return;
  if (solanaWithdrawAsset === 'USDC') {
    const avail = getSpendableSolanaUsdc();
    amtInput.value = floorDecimals(avail * pct, 6).toString();
  } else {
    const reservedSol = Number(vaultData?.reserved_solana_sol || 0);
    const feeToDeduct = getSolanaWithdrawFeeToDeduct(reservedSol);
    const maxSol = Math.max(0, (vaultData.solana_sol_balance || 0) - reservedSol - feeToDeduct);
    amtInput.value = maxSol > 0 ? parseFloat((maxSol * pct).toFixed(9)).toString() : "0.000000";
  }
  validateSolanaWithdrawInput();
}

function setSolanaWithdrawMax() {
  const inp = document.getElementById('solana-withdraw-amount');
  if (!inp || !vaultData) return;
  if (solanaWithdrawAsset === 'USDC') {
    const avail = getSpendableSolanaUsdc();
    inp.value = avail > 0 ? floorDecimals(avail, 6).toString() : "0.00";
  } else {
    const reservedSol = Number(vaultData?.reserved_solana_sol || 0);
    const feeToDeduct = getSolanaWithdrawFeeToDeduct(reservedSol);
    const maxSol = Math.max(0, (vaultData.solana_sol_balance || 0) - reservedSol - feeToDeduct);
    inp.value = maxSol > 0 ? parseFloat(maxSol.toFixed(9)).toString() : "0.000000";
  }
  validateSolanaWithdrawInput();
}

