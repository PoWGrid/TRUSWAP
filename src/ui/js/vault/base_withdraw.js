function validateBaseWithdrawInput() {
  const destInput = document.getElementById('base-withdraw-dest');
  const amtInput = document.getElementById('base-withdraw-amount');
  const hint = document.getElementById('base-dest-hint');
  const btn = document.getElementById('btn-base-do-withdraw');
  const statusBox = document.getElementById('base-withdraw-status');

  const dest = destInput ? destInput.value.trim() : "";
  const amt = amtInput ? parseFloat(amtInput.value) || 0 : 0;

  let validDest = false;
  if (dest.startsWith('0x') && dest.length === 42) {
    validDest = true;
    if (hint) {
      hint.innerText = "✓ Valid Base EVM Address format";
      hint.style.color = "var(--accent-green)";
    }
  } else if (dest.length > 0) {
    if (hint) {
      hint.innerText = "Invalid Base address (must start with '0x', 42 chars)";
      hint.style.color = "var(--accent-red)";
    }
  } else {
    if (hint) {
      hint.innerText = "Must start with '0x' (42 characters EVM)";
      hint.style.color = "var(--text-dim)";
    }
  }

  const feeToDeduct = currentBaseGasEstimate?.total_fee_eth ? (currentBaseGasEstimate.total_fee_eth * 1.15) : 0.000010;
  const reservedBaseEth = Number(vaultData?.reserved_base_eth || 0);
  const ethBal = vaultData ? (vaultData.base_eth_balance || 0) : 0;
  const unreservedEth = Math.max(0, ethBal - reservedBaseEth);
  const rawAvail = baseWithdrawAsset === 'USDC'
    ? (typeof getSpendableBaseUsdc === 'function' ? getSpendableBaseUsdc() : Math.max(0, (vaultData ? (vaultData.base_usdc_balance || 0) - Number(vaultData.allocated_base_usdc || 0) : 0)))
    : Math.max(0, unreservedEth - feeToDeduct);

  // Epsilon tolerance for display/input rounding (e.g. typing 2.61 when exact balance is 2.607692)
  const epsilon = baseWithdrawAsset === 'USDC' ? 0.000001 : 0.000002;
  const avail = rawAvail + epsilon;

  const gasNeeded = currentBaseGasEstimate?.total_fee_eth || 0.000008;
  const hasGasForTx = unreservedEth >= gasNeeded;

  // Validation check
  const hasEnough = amt > 0 && amt <= avail;
  const canSubmit = validDest && hasEnough && hasGasForTx;
  if (btn) btn.disabled = !canSubmit;

  if (amt > 0 && amt > avail) {
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      const maxDisplay = baseWithdrawAsset === 'USDC' ? floorDecimals(rawAvail, 6) : floorDecimals(rawAvail, 6).toFixed(6);
      statusBox.textContent = `Capped to available ${baseWithdrawAsset} balance: ${maxDisplay} ${baseWithdrawAsset}`;
    }
  } else if (amt > 0 && !hasGasForTx) {
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      const resNote = reservedBaseEth > 0 ? `, ${reservedBaseEth.toFixed(6)} ETH reserved for active swaps` : '';
      statusBox.textContent = `Insufficient unreserved ETH balance to cover network gas (~${gasNeeded.toFixed(6)} ETH required, vault has ${ethBal.toFixed(6)} ETH${resNote}).`;
    }
  } else if (statusBox && statusBox.dataset.statusType === 'validation-error') {
    statusBox.style.display = 'none';
    delete statusBox.dataset.statusType;
  }
}

function setBaseWithdrawStatus(statusBox, statusType, message, isPending = false, isSuccess = false) {
  if (!statusBox) return;
  statusBox.dataset.statusType = statusType;
  statusBox.style.display = 'block';
  if (isSuccess) {
    statusBox.style.background = 'rgba(16, 185, 129, 0.12)';
    statusBox.style.color = '#34d399';
    statusBox.style.border = '1px solid rgba(16, 185, 129, 0.3)';
  } else if (isPending) {
    statusBox.style.background = 'rgba(0, 82, 255, 0.12)';
    statusBox.style.color = '#38bdf8';
    statusBox.style.border = '1px solid rgba(0, 82, 255, 0.3)';
  } else {
    statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
    statusBox.style.color = '#f87171';
    statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
  }
  statusBox.textContent = message;
  if (isPending || isSuccess || statusType === 'tx-error') {
    setTimeout(() => {
      try { statusBox.scrollIntoView({ behavior: 'smooth', block: 'nearest' }); } catch (e) {}
    }, 50);
  }
}

function renderBaseWithdrawTxSuccess(statusBox, prefixText, rawHash) {
  if (!statusBox) return;
  const safeHash = sanitizeIdentifier(rawHash);
  setBaseWithdrawStatus(statusBox, 'result', prefixText, false, true);
  const link = document.createElement('a');
  link.href = `${BASE_EXPLORER_URL}/tx/${encodeURIComponent(safeHash)}`;
  link.target = '_blank';
  link.rel = 'noopener noreferrer';
  link.style.color = '#38bdf8';
  link.style.textDecoration = 'underline';
  link.style.cursor = 'pointer';
  link.textContent = safeHash ? `${safeHash.slice(0, 14)}...` : 'View TX';
  link.addEventListener('click', (ev) => {
    if (typeof openExternalUrl === 'function') {
      ev.preventDefault();
      openExternalUrl(link.href);
    }
  });
  statusBox.appendChild(link);
}

async function submitBaseWithdraw() {
  const destEl = document.getElementById('base-withdraw-dest');
  const amtEl = document.getElementById('base-withdraw-amount');
  const btn = document.getElementById('btn-base-do-withdraw');
  const statusBox = document.getElementById('base-withdraw-status');

  const dest = destEl ? destEl.value.trim() : '';
  const amt = amtEl ? parseFloat(amtEl.value) : 0;

  if (!dest || !dest.startsWith('0x') || dest.length !== 42) {
    const msg = "Please enter a valid recipient 0x... EVM Base address.";
    if (typeof showToast === 'function') showToast(msg, "warning");
    setBaseWithdrawStatus(statusBox, 'validation-error', msg);
    return;
  }
  if (!amt || isNaN(amt) || amt <= 0) {
    const msg = "Please enter a valid amount greater than 0.";
    if (typeof showToast === 'function') showToast(msg, "warning");
    setBaseWithdrawStatus(statusBox, 'validation-error', msg);
    return;
  }

  const feeToDeduct = currentBaseGasEstimate?.total_fee_eth ? (currentBaseGasEstimate.total_fee_eth * 1.15) : 0.000010;
  const reservedBaseEth = Number(vaultData?.reserved_base_eth || 0);
  const rawAvail = baseWithdrawAsset === 'USDC'
    ? (typeof getSpendableBaseUsdc === 'function' ? getSpendableBaseUsdc() : Math.max(0, (vaultData ? (vaultData.base_usdc_balance || 0) - Number(vaultData.allocated_base_usdc || 0) : 0)))
    : Math.max(0, (vaultData ? (vaultData.base_eth_balance || 0) : 0) - reservedBaseEth - feeToDeduct);

  const epsilon = baseWithdrawAsset === 'USDC' ? 0.000001 : 0.000002;
  if (amt > (rawAvail + epsilon)) {
    const msg = `Insufficient ${baseWithdrawAsset} balance. Have: ${rawAvail} ${baseWithdrawAsset}, Requested: ${amt} ${baseWithdrawAsset}`;
    if (typeof showToast === 'function') showToast(msg, "warning");
    setBaseWithdrawStatus(statusBox, 'validation-error', msg);
    return;
  }

  // Safely clamp actual broadcast amount to exact raw balance if user rounded up slightly
  const actualSendAmt = Math.min(amt, rawAvail);

  if (btn) {
    btn.disabled = true;
    btn.innerText = "Broadcasting EVM transaction...";
  }
  setBaseWithdrawStatus(statusBox, 'pending', `Signing & broadcasting ${baseWithdrawAsset} withdrawal on ${BASE_NETWORK_NAME}...`, true, false);

  try {
    if (typeof sendSocketAction !== 'function') {
      throw new Error("WebSocket connection is not active");
    }
    const data = await sendSocketAction('withdraw_base', {
      asset: baseWithdrawAsset,
      destination: dest,
      amount: actualSendAmt
    });

    if (!data || (data.status && data.status !== 'ok')) {
      throw new Error((data && (data.message || data.error)) || "Withdrawal failed");
    }

    const rawHash = typeof data === 'string' ? data : (data.tx_hash || data.txid || '');
    renderBaseWithdrawTxSuccess(statusBox, `✓ ${baseWithdrawAsset} Withdrawal broadcasted! TX: `, rawHash);

    if (typeof showToast === 'function') {
      showToast(`Broadcasted ${amt} ${baseWithdrawAsset} to ${dest.slice(0, 8)}...`);
    }

    if (amtEl) amtEl.value = '';
    if (destEl) destEl.value = '';
    fetchVaultStatus(true);

  } catch (e) {
    console.error("Base withdraw error:", e);
    setBaseWithdrawStatus(statusBox, 'tx-error', `Withdrawal error: ${e.message}`);
    if (typeof showToast === 'function') {
      showToast(`Withdrawal failed: ${e.message}`);
    }
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.innerText = "Broadcast Base Withdrawal";
    }
    validateBaseWithdrawInput();
  }
}

async function submitBasePendingWithdraw() {
  const btn = document.getElementById('btn-base-recover-pending');
  const statusBox = document.getElementById('base-withdraw-status');
  const origLabel = btn ? btn.textContent : 'Withdraw Pending USDC';
  if (btn) {
    btn.disabled = true;
    btn.textContent = 'Recovering...';
  }
  setBaseWithdrawStatus(statusBox, 'pending', `Calling withdrawPending() on BaseHTLC (${BASE_NETWORK_NAME})...`, true, false);
  try {
    if (typeof sendSocketAction !== 'function') {
      throw new Error("WebSocket connection is not active");
    }
    const data = await sendSocketAction('withdraw_pending_base', {});
    if (!data || (data.status && data.status !== 'ok')) {
      throw new Error((data && (data.message || data.error)) || "Pending BaseHTLC recovery failed");
    }
    const rawHash = typeof data === 'string' ? data : (data.tx_hash || data.txid || '');
    renderBaseWithdrawTxSuccess(statusBox, "✓ Recovered pending BaseHTLC USDC! TX: ", rawHash);
    if (typeof showToast === 'function') {
      showToast("✓ Recovered pending BaseHTLC USDC!");
    }
    fetchVaultStatus(true);
  } catch (e) {
    console.error("Base pending withdrawal error:", e);
    setBaseWithdrawStatus(statusBox, 'tx-error', `Pending recovery error: ${e.message}`);
    if (typeof showToast === 'function') {
      showToast(`Pending recovery failed: ${e.message}`);
    }
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = origLabel;
    }
  }
}

