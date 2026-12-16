function validateSolanaWithdrawInput() {
  const destInput = document.getElementById('solana-withdraw-dest');
  const amtInput = document.getElementById('solana-withdraw-amount');
  const hint = document.getElementById('solana-dest-hint');
  const btn = document.getElementById('btn-solana-do-withdraw');
  const statusBox = document.getElementById('solana-withdraw-status');

  const dest = destInput ? destInput.value.trim() : "";
  const amt = amtInput ? parseFloat(amtInput.value) || 0 : 0;

  let validDest = false;
  const b58Regex = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
  if (b58Regex.test(dest)) {
    validDest = true;
    if (hint) {
      hint.innerText = "✓ Valid Solana Base58 Address format";
      hint.style.color = "var(--accent-green)";
    }
  } else if (dest.length > 0) {
    if (hint) {
      hint.innerText = "Invalid Solana address (must be 32-44 Base58 characters)";
      hint.style.color = "var(--accent-red)";
    }
  } else {
    if (hint) {
      hint.innerText = "Base58 string (32 to 44 characters)";
      hint.style.color = "var(--text-dim)";
    }
  }

  const reservedSol = Number(vaultData?.reserved_solana_sol || 0);
  const feeToDeduct = typeof getSolanaWithdrawFeeToDeduct === 'function'
    ? getSolanaWithdrawFeeToDeduct(reservedSol)
    : (reservedSol > 0 ? Math.max(0.00003, Number(vaultData?.estimated_sol_transfer_fee || 0)) : 0.000005);
  const solBal = vaultData ? (vaultData.solana_sol_balance || 0) : 0;
  const rawAvail = solanaWithdrawAsset === 'USDC'
    ? (typeof getSpendableSolanaUsdc === 'function' ? getSpendableSolanaUsdc() : Math.max(0, (vaultData ? (vaultData.solana_usdc_balance || 0) - Number(vaultData.allocated_solana_usdc || 0) : 0)))
    : Math.max(0, solBal - reservedSol - feeToDeduct);

  const epsilon = solanaWithdrawAsset === 'USDC' ? 0.000001 : 0.000002;
  const avail = rawAvail + epsilon;

  const gasNeeded = Math.max(0.00003, Number(vaultData?.estimated_sol_transfer_fee || 0));
  const unreservedSol = Math.max(0, solBal - reservedSol);
  const hasGasForTx = unreservedSol >= gasNeeded || solanaWithdrawAsset === 'SOL';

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
      const maxDisplay = solanaWithdrawAsset === 'USDC' ? floorDecimals(rawAvail, 6) : floorDecimals(rawAvail, 6).toFixed(6);
      statusBox.textContent = `Capped to available ${solanaWithdrawAsset} balance: ${maxDisplay} ${solanaWithdrawAsset}`;
    }
  } else if (amt > 0 && !hasGasForTx) {
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      const resNote = reservedSol > 0 ? `, ${reservedSol.toFixed(6)} SOL reserved for active swaps` : '';
      statusBox.textContent = `Insufficient unreserved SOL balance to cover Solana transaction fee (~${gasNeeded.toFixed(6)} SOL required, vault has ${solBal.toFixed(6)} SOL${resNote}).`;
    }
  } else if (statusBox && statusBox.dataset.statusType === 'validation-error') {
    statusBox.style.display = 'none';
    delete statusBox.dataset.statusType;
  }
}

function setSolanaWithdrawStatus(statusBox, statusType, message, isPending = false, isSuccess = false) {
  if (!statusBox) return;
  statusBox.dataset.statusType = statusType;
  statusBox.style.display = 'block';
  if (isSuccess) {
    statusBox.style.background = 'rgba(16, 185, 129, 0.12)';
    statusBox.style.color = '#34d399';
    statusBox.style.border = '1px solid rgba(16, 185, 129, 0.3)';
  } else if (isPending) {
    statusBox.style.background = 'rgba(153, 69, 255, 0.12)';
    statusBox.style.color = '#14F195';
    statusBox.style.border = '1px solid rgba(20, 241, 149, 0.3)';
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

function renderSolanaWithdrawTxSuccess(statusBox, prefixText, rawSig) {
  if (!statusBox) return;
  const cluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
  const safeSig = sanitizeIdentifier(rawSig);
  const txExplorerUrl = typeof getExplorerTxUrl === 'function'
    ? getExplorerTxUrl(true, safeSig)
    : `https://explorer.solana.com/tx/${encodeURIComponent(safeSig)}${cluster}`;
  setSolanaWithdrawStatus(statusBox, 'result', prefixText, false, true);
  const link = document.createElement('a');
  link.href = txExplorerUrl;
  link.target = '_blank';
  link.rel = 'noopener noreferrer';
  link.style.color = '#14F195';
  link.style.textDecoration = 'underline';
  link.style.cursor = 'pointer';
  link.textContent = safeSig ? `${safeSig.slice(0, 14)}...` : 'View TX';
  link.addEventListener('click', (ev) => {
    if (typeof openExternalUrl === 'function') {
      ev.preventDefault();
      openExternalUrl(link.href);
    }
  });
  statusBox.appendChild(link);
}

async function submitSolanaWithdraw() {
  const destEl = document.getElementById('solana-withdraw-dest');
  const amtEl = document.getElementById('solana-withdraw-amount');
  const btn = document.getElementById('btn-solana-do-withdraw');
  const statusBox = document.getElementById('solana-withdraw-status');

  const dest = destEl ? destEl.value.trim() : '';
  const amt = amtEl ? parseFloat(amtEl.value) : 0;

  const b58Regex = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
  if (!dest || !b58Regex.test(dest)) {
    const msg = "Please enter a valid recipient Solana Base58 address.";
    if (typeof showToast === 'function') showToast(msg, "warning");
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = msg;
    }
    return;
  }
  if (!amt || isNaN(amt) || amt <= 0) {
    const msg = "Please enter a valid amount greater than 0.";
    if (typeof showToast === 'function') showToast(msg, "warning");
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = msg;
    }
    return;
  }

  const reservedSol = Number(vaultData?.reserved_solana_sol || 0);
  const feeToDeduct = typeof getSolanaWithdrawFeeToDeduct === 'function'
    ? getSolanaWithdrawFeeToDeduct(reservedSol)
    : (reservedSol > 0 ? Math.max(0.00003, Number(vaultData?.estimated_sol_transfer_fee || 0)) : 0.000005);
  const rawAvail = solanaWithdrawAsset === 'USDC'
    ? (typeof getSpendableSolanaUsdc === 'function' ? getSpendableSolanaUsdc() : Math.max(0, (vaultData ? (vaultData.solana_usdc_balance || 0) - Number(vaultData.allocated_solana_usdc || 0) : 0)))
    : Math.max(0, (vaultData ? (vaultData.solana_sol_balance || 0) : 0) - reservedSol - feeToDeduct);

  const epsilon = solanaWithdrawAsset === 'USDC' ? 0.000001 : 0.000002;
  if (amt > (rawAvail + epsilon)) {
    const msg = `Insufficient ${solanaWithdrawAsset} balance. Have: ${rawAvail} ${solanaWithdrawAsset}, Requested: ${amt} ${solanaWithdrawAsset}`;
    if (typeof showToast === 'function') showToast(msg, "warning");
    setSolanaWithdrawStatus(statusBox, 'validation-error', msg);
    return;
  }

  const actualSendAmt = Math.min(amt, rawAvail);

  if (btn) {
    btn.disabled = true;
    btn.innerText = "Broadcasting Solana transaction...";
  }
  setSolanaWithdrawStatus(statusBox, 'pending', `Signing & broadcasting ${solanaWithdrawAsset} withdrawal on Solana...`, true, false);

  try {
    if (typeof sendSocketAction === 'function') {
      const data = await sendSocketAction('withdraw_solana', {
        asset: solanaWithdrawAsset,
        destination: dest,
        amount: actualSendAmt
      });

      if (!data || (data.status && data.status !== 'ok')) {
        throw new Error((data && (data.message || data.error)) || "Withdrawal failed");
      }

      const rawSig = typeof data === 'string' ? data : (data.tx_hash || data.txid || '');
      renderSolanaWithdrawTxSuccess(statusBox, `✓ ${solanaWithdrawAsset} Withdrawal broadcasted! TX: `, rawSig);

      if (typeof showToast === 'function') {
        showToast(`Broadcasted ${amt} ${solanaWithdrawAsset} to ${dest.slice(0, 8)}...`);
      }

      if (amtEl) amtEl.value = '';
      if (destEl) destEl.value = '';
      fetchVaultStatus(true);
    } else {
      throw new Error("WebSocket connection is not active");
    }
  } catch (e) {
    console.error("Solana withdraw error:", e);
    let errMsg = e.message || "Withdrawal failed";
    if (errMsg.includes("insufficient funds for rent") || errMsg.includes("InsufficientFundsForRent")) {
      errMsg = "Solana network rule: Account cannot be left with dust below rent exemption. Either sweep 100% of your SOL or keep at least 0.00089 SOL.";
    }
    setSolanaWithdrawStatus(statusBox, 'tx-error', `Withdrawal error: ${errMsg}`);
    if (typeof showToast === 'function') {
      showToast(`Withdrawal failed: ${errMsg}`);
    }
  } finally {
    if (btn) {
      btn.innerText = "Broadcast Solana Withdrawal";
    }
    validateSolanaWithdrawInput();
  }
}

async function submitSolanaPendingWithdraw() {
  const inputEl = document.getElementById('solana-pending-swap-id');
  const btn = document.getElementById('btn-solana-recover-pending');
  const statusBox = document.getElementById('solana-withdraw-status');
  const rawSid = inputEl ? inputEl.value.trim() : '';
  const cleanSid = rawSid.replace(/^0[xX]/, '');
  const isValidHex = /^[0-9a-fA-F]{64}$/.test(cleanSid);
  const isValidB58 = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(cleanSid);
  if (!cleanSid || (!isValidHex && !isValidB58)) {
    const msg = "Enter a valid 64-hex (or Base58) Solana Swap ID.";
    if (typeof showToast === 'function') showToast(msg, "warning");
    setSolanaWithdrawStatus(statusBox, 'validation-error', msg);
    return;
  }

  const origLabel = btn ? btn.textContent : 'Withdraw Pending';
  if (btn) {
    btn.disabled = true;
    btn.textContent = 'Recovering...';
  }
  setSolanaWithdrawStatus(statusBox, 'pending', 'Signing withdraw_pending on Solana HTLC...', true, false);
  try {
    if (typeof sendSocketAction !== 'function') {
      throw new Error("WebSocket connection is not active");
    }
    const data = await sendSocketAction('withdraw_pending_solana', { swap_id: rawSid });
    if (!data || (data.status && data.status !== 'ok')) {
      throw new Error((data && (data.message || data.error)) || "Pending Solana recovery failed");
    }
    const rawSig = typeof data === 'string' ? data : (data.tx_hash || data.txid || '');
    renderSolanaWithdrawTxSuccess(statusBox, '✓ Recovered pending Solana USDC! TX: ', rawSig);
    if (typeof showToast === 'function') {
      showToast('✓ Recovered pending Solana USDC!');
    }
    if (inputEl) inputEl.value = '';
    fetchVaultStatus(true);
  } catch (e) {
    console.error("Solana pending withdraw error:", e);
    setSolanaWithdrawStatus(statusBox, 'tx-error', `Pending recovery error: ${e.message}`);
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

