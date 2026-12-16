function openBaseModal(tab = 'deposit') {
  document.body.classList.add('modal-open');
  const modal = document.getElementById('base-vault-modal');
  if (modal) modal.classList.add('open');
  switchBaseTab(tab);
  fetchVaultStatus(true);
}

function closeBaseModal() {
  if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
  document.body.classList.remove('modal-open');
  const modal = document.getElementById('base-vault-modal');
  if (modal) modal.classList.remove('open');
  const statusBox = document.getElementById('base-withdraw-status');
  if (statusBox) statusBox.style.display = 'none';
  baseExportRevealed.priv = false;
  baseExportRevealed.mnemonic = false;
  if (vaultExportData) renderBaseExport();
  vaultExportData = null;
  if (typeof exportKeysData !== 'undefined') exportKeysData = null;
}

function switchBaseTab(tab) {
  const tabs = ['deposit', 'withdraw', 'explorer', 'export'];
  tabs.forEach(t => {
    const btn = document.getElementById(`btab-btn-${t}`);
    const pane = document.getElementById(`btab-pane-${t}`);
    if (btn) btn.classList.toggle('active', t === tab);
    if (pane) pane.classList.toggle('active', t === tab);
  });

  if (tab !== 'export') {
    baseExportRevealed.priv = false;
    baseExportRevealed.mnemonic = false;
    if (vaultExportData && typeof renderBaseExport === 'function') renderBaseExport();
    vaultExportData = null;
    if (typeof exportKeysData !== 'undefined') exportKeysData = null;
  }

  if (tab === 'deposit') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    setTimeout(() => renderBaseQrCode(true), 50);
  } else if (tab === 'withdraw') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    fetchBaseGasEstimate();
    validateBaseWithdrawInput();
  } else if (tab === 'explorer') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
    const addr = (vaultData && vaultData.base_address) ? vaultData.base_address : (document.getElementById('base-wallet-address') ? document.getElementById('base-wallet-address').innerText : '');
    setTextIfChanged('explorer-base-address', addr || 'Loading...');
    const link = document.getElementById('link-basescan-addr');
    if (link && addr && !addr.includes('Detecting') && !addr.includes('Loading')) {
      link.href = typeof getExplorerAddressUrl === 'function' ? getExplorerAddressUrl(false, addr) : `${BASE_EXPLORER_URL}/address/${addr}`;
    }
    const baseHtlc = typeof getActiveHtlcAddress === 'function' ? getActiveHtlcAddress(false) : BASE_HTLC_ADDR;
    const baseUsdc = typeof getActiveUsdcAddress === 'function' ? getActiveUsdcAddress(false) : BASE_USDC_ADDR;
    if (baseHtlc) {
      setTextIfChanged('explorer-htlc-address', baseHtlc);
      const htlcLink = document.getElementById('link-basescan-htlc');
      if (htlcLink) htlcLink.href = typeof getExplorerHtlcUrl === 'function' ? getExplorerHtlcUrl(false) : `${BASE_EXPLORER_URL}/address/${baseHtlc}`;
    }
    if (baseUsdc) {
      setTextIfChanged('explorer-usdc-address', baseUsdc);
      const usdcLink = document.getElementById('link-basescan-usdc');
      if (usdcLink) usdcLink.href = typeof getExplorerUsdcUrl === 'function' ? getExplorerUsdcUrl(false) : `${BASE_EXPLORER_URL}/token/${baseUsdc}`;
    }
  } else if (tab === 'export') {
    if (typeof toggleSecureFlag === 'function') toggleSecureFlag(true);
    fetchBaseExport();
  }
}

function renderBaseQrCode(force = false) {
  const addr = (vaultData && vaultData.base_address) ? vaultData.base_address : (document.getElementById('base-wallet-address') ? document.getElementById('base-wallet-address').innerText : '');
  if (!addr || addr.includes('Detecting') || addr.includes('Loading')) return;
  const container = document.getElementById('base-vault-qrcode');
  if (!container) return;

  if (!force && baseQrRenderedForAddr === addr && container.querySelector('canvas')) {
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
      baseQrRenderedForAddr = addr;
      const cv = container.querySelector('canvas');
      if (cv) cv.style.setProperty('display', 'block', 'important');
      setTimeout(() => {
        const cv = container.querySelector('canvas');
        if (cv) cv.style.setProperty('display', 'block', 'important');
      }, 30);
    } catch (e) {
      console.warn("Base QRCode error:", e);
    }
  }
}

function getSpendableBaseUsdc() {
  if (!vaultData) return 0;
  return Math.max(0, (vaultData.base_usdc_balance || 0) - Number(vaultData.allocated_base_usdc || 0));
}

function getSpendableBaseEth() {
  if (!vaultData) return 0;
  return Math.max(0, (vaultData.base_eth_balance || 0) - Number(vaultData.reserved_base_eth || 0));
}

function setBaseWithdrawAsset(asset) {
  baseWithdrawAsset = asset;
  currentBaseGasEstimate = null;
  const btnUsdc = document.getElementById('btn-base-asset-usdc');
  const btnEth = document.getElementById('btn-base-asset-eth');
  const label = document.getElementById('base-withdraw-asset-label');
  const adorn = document.getElementById('base-withdraw-adornment');
  const availLabel = document.getElementById('base-modal-avail-bal');

  if (btnUsdc) btnUsdc.classList.toggle('highlight', asset === 'USDC');
  if (btnEth) btnEth.classList.toggle('highlight', asset === 'ETH');
  if (label) label.innerText = asset;
  if (adorn) adorn.innerText = asset;

  const usdcBal = getSpendableBaseUsdc();
  const allocUsdc = Number(vaultData?.allocated_base_usdc || 0);
  const ethBal = getSpendableBaseEth();
  const reservedEth = Number(vaultData?.reserved_base_eth || 0);
  if (availLabel) {
    availLabel.innerText = asset === 'USDC'
      ? `${usdcBal > 0 ? (usdcBal % 1 === 0 ? usdcBal.toFixed(2) : floorDecimals(usdcBal, 6).toString()) : "0.00"} USDC${allocUsdc > 0 ? ` (Locked: ${floorDecimals(allocUsdc, 4)})` : ''}`
      : `${floorDecimals(ethBal, 6).toFixed(6)} ETH${reservedEth > 0 ? ` (Reserved: ${floorDecimals(reservedEth, 6).toFixed(6)})` : ''}`;
  }

  const inp = document.getElementById('base-withdraw-amount');
  if (inp) inp.value = '';
  fetchBaseGasEstimate();
  validateBaseWithdrawInput();
}

function floorDecimals(num, decimals) {
  if (!num || isNaN(num) || num <= 0) return 0;
  const factor = Math.pow(10, decimals);
  return Math.floor((Number(num) + 1e-12) * factor) / factor;
}

function setBaseWithdrawPercent(pct) {
  if (pct >= 1.0) {
    setBaseWithdrawMax();
    return;
  }
  const amtInput = document.getElementById('base-withdraw-amount');
  if (!amtInput || !vaultData) return;
  if (baseWithdrawAsset === 'USDC') {
    const avail = getSpendableBaseUsdc();
    amtInput.value = floorDecimals(avail * pct, 6).toString();
  } else {
    const feeToDeduct = currentBaseGasEstimate?.total_fee_eth ? (currentBaseGasEstimate.total_fee_eth * 1.15) : 0.000010;
    const maxEth = Math.max(0, getSpendableBaseEth() - feeToDeduct);
    amtInput.value = floorDecimals(maxEth * pct, 6).toFixed(6);
  }
  validateBaseWithdrawInput();
}

function setBaseWithdrawMax() {
  const inp = document.getElementById('base-withdraw-amount');
  if (!inp || !vaultData) return;
  if (baseWithdrawAsset === 'USDC') {
    const avail = getSpendableBaseUsdc();
    inp.value = avail > 0 ? floorDecimals(avail, 6).toString() : "0.00";
  } else {
    const feeToDeduct = currentBaseGasEstimate?.total_fee_eth ? (currentBaseGasEstimate.total_fee_eth * 1.15) : 0.000010;
    const maxEth = Math.max(0, getSpendableBaseEth() - feeToDeduct);
    inp.value = maxEth > 0 ? floorDecimals(maxEth, 6).toFixed(6) : "0.000000";
  }
  validateBaseWithdrawInput();
}

