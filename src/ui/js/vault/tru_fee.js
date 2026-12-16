// --- Fee Calculation & Withdrawal Validation ---
function getAllocatedTruAtoms() {
  return BigInt((vaultData && vaultData.allocated_tru_atoms) || 0);
}

function getSpendableTruAtoms() {
  const confAtoms = BigInt(vaultData.confirmed_atoms !== undefined ? vaultData.confirmed_atoms : (vaultData.balance_atoms || 0));
  const allocAtoms = getAllocatedTruAtoms();
  return confAtoms > allocAtoms ? confAtoms - allocAtoms : 0n;
}

function calculateExactFee(amountTru) {
  const amountAtoms = BigInt(Math.floor((parseFloat(amountTru) || 0) * 1e8));
  const confirmedUtxos = (vaultData.utxos || []).filter(u => u.confirmations > 0 && u.block_height > 0);
  const allocAtoms = getAllocatedTruAtoms();
  const spendableAtoms = getSpendableTruAtoms();

  const sweepVin = Math.max(1, confirmedUtxos.length);
  const varintSweepVin = sweepVin < 0xfd ? 1 : 3;
  const sweepBytes = 8 + varintSweepVin + (sweepVin * 148) + 1 + 34; // 1 output
  const sweepFeeAtoms = BigInt(sweepBytes * 1 + 10);

  const isSweep = allocAtoms === 0n && spendableAtoms > 0n && (amountAtoms === 0n || amountAtoms >= (spendableAtoms - sweepFeeAtoms));

  let vinCount = 1;
  if (confirmedUtxos.length > 0) {
    if (isSweep) {
      vinCount = sweepVin;
    } else {
      let sum = 0n;
      let count = 0;
      for (const u of confirmedUtxos) {
        sum += BigInt(u.amount_atoms || 0);
        count++;
        const varintC = count < 0xfd ? 1 : 3;
        const estFee = BigInt((8 + varintC + (count * 148) + 1 + 68) + 10);
        if (sum >= amountAtoms + estFee) break;
      }
      vinCount = Math.max(1, count);
    }
  }

  const voutCount = isSweep ? 1 : 2;
  const varintVin = vinCount < 0xfd ? 1 : 3;
  const varintVout = voutCount < 0xfd ? 1 : 3;
  const txBytes = 8 + varintVin + (vinCount * 148) + varintVout + (voutCount * 34);

  const feeAtoms = BigInt(txBytes * 1 + 10);
  const feeTru = Number(feeAtoms) / 1e8;

  return {
    vinCount,
    voutCount,
    txBytes,
    feeAtoms,
    feeTru,
    isSweep
  };
}

function validateWithdrawInput() {
  const destInput = document.getElementById('modal-withdraw-dest');
  const amtInput = document.getElementById('modal-withdraw-amount');
  const hint = document.getElementById('modal-dest-hint');
  const netDisplay = document.getElementById('modal-withdraw-net');
  const btn = document.getElementById('btn-modal-do-withdraw');
  const feeText = document.getElementById('modal-fee-atoms-text');
  const statusBox = document.getElementById('modal-withdraw-status');

  const dest = destInput ? destInput.value.trim() : "";
  let amt = amtInput ? parseFloat(amtInput.value) || 0 : 0;
  let amtAtoms = BigInt(Math.floor(amt * 1e8));

  const calc = calculateExactFee(amt);
  const feeAtoms = calc.feeAtoms;
  const feeTru = calc.feeTru;

  if (feeText) {
    feeText.innerText = `${feeTru.toFixed(8)} TRU`;
  }

  let validDest = false;
  const isP2pkhTru = dest.startsWith('T') && dest.length >= 33 && dest.length <= 35;
  const isQuantumTru = /^truq1:(?:[0-9a-fA-F]{138}|[0-9a-fA-F]{208}):[0-9a-fA-F]{16}$/.test(dest);
  const ownTruAddr = (typeof vaultData !== 'undefined' && vaultData && vaultData.address) ? String(vaultData.address).trim() : '';
  const isSelfTransfer = Boolean(ownTruAddr && !ownTruAddr.includes('Detecting') && dest === ownTruAddr);
  if (isSelfTransfer) {
    if (hint) {
      hint.innerText = "Cannot withdraw to the same active TRU wallet address";
      hint.style.color = "var(--accent-red)";
    }
  } else if (isP2pkhTru || isQuantumTru) {
    validDest = true;
    if (hint) {
      hint.innerText = isQuantumTru
        ? "✓ Valid Quantum TRU Descriptor (truq1:)"
        : "✓ Valid TRU Address format";
      hint.style.color = "var(--accent-green)";
    }
  } else if (dest.length > 0) {
    if (hint) {
      hint.innerText = dest.startsWith('truq1:')
        ? "Invalid truq1: descriptor (must match truq1:<138|208 hex>:<16 hex>)"
        : "Invalid TRU address (must start with 'T' [33-35 chars] or 'truq1:...')";
      hint.style.color = "var(--accent-red)";
    }
  } else {
    if (hint) {
      hint.innerText = "Must start with 'T' (TRU Base58Check) or 'truq1:' (Quantum WOTS+)";
      hint.style.color = "var(--text-dim)";
    }
  }

  if (netDisplay) {
    const totalDeducted = amt > 0 ? (amt + feeTru) : 0;
    netDisplay.innerText = `${totalDeducted.toFixed(8)} TRU`;
  }

  const allocAtoms = getAllocatedTruAtoms();
  const spendableAtoms = getSpendableTruAtoms();
  const maxAtoms = spendableAtoms > feeAtoms ? spendableAtoms - feeAtoms : 0n;
  const maxTru = Number(maxAtoms) / 1e8;

  if (amt > maxTru && maxTru > 0) {
    amtInput.value = maxTru.toFixed(8);
    amt = maxTru;
    amtAtoms = maxAtoms;
    if (netDisplay) {
      netDisplay.innerText = `${(amt + feeTru).toFixed(8)} TRU`;
    }
  }

  const totalNeeded = amtAtoms + feeAtoms;
  const hasEnoughConfirmed = amt > 0 && totalNeeded <= spendableAtoms;
  const canSubmit = validDest && hasEnoughConfirmed;
  if (btn) {
    btn.disabled = !canSubmit;
  }

  if (amtAtoms > 0n && totalNeeded > spendableAtoms) {
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(255, 184, 0, 0.08)';
      statusBox.style.color = 'var(--tru-gold)';
      statusBox.style.border = '1px solid rgba(255, 184, 0, 0.3)';
      const unconfAtoms = BigInt(vaultData.unconfirmed_atoms || 0);
      if (allocAtoms > 0n) {
        const allocTru = (Number(allocAtoms) / 1e8).toFixed(4);
        statusBox.textContent = `${allocTru} TRU is locked by active sell orders/swaps. Spendable: ${(Number(spendableAtoms) / 1e8).toFixed(8)} TRU.`;
      } else if (unconfAtoms > 0n) {
        const unconfTru = (Number(unconfAtoms) / 1e8).toFixed(4);
        statusBox.textContent = `Cannot spend unconfirmed change (${unconfTru} TRU) from mempool. Please wait for 1 block confirmation (~60s). Spendable: ${(Number(spendableAtoms) / 1e8).toFixed(8)} TRU.`;
      } else {
        statusBox.textContent = `Insufficient confirmed balance: ${(Number(spendableAtoms) / 1e8).toFixed(8)} TRU available.`;
      }
    }
  } else if (statusBox && statusBox.dataset.statusType === 'validation-error') {
    statusBox.style.display = 'none';
    delete statusBox.dataset.statusType;
  }
}

function setWithdrawPercent(pct) {
  if (pct >= 1.0) {
    setMaxWithdraw();
    return;
  }
  const spendableAtoms = getSpendableTruAtoms();
  if (spendableAtoms === 0n) return;
  const targetAtoms = Math.floor(Number(spendableAtoms) * pct);
  const amtInput = document.getElementById('modal-withdraw-amount');
  if (amtInput) {
    amtInput.value = (targetAtoms / 1e8).toFixed(8);
    validateWithdrawInput();
  }
}

function setMaxWithdraw() {
  const spendableAtoms = getSpendableTruAtoms();
  const allocAtoms = getAllocatedTruAtoms();
  if (spendableAtoms === 0n) {
    const amtInput = document.getElementById('modal-withdraw-amount');
    if (amtInput) amtInput.value = "0.00000000";
    validateWithdrawInput();
    return;
  }

  const confirmedUtxos = (vaultData.utxos || []).filter(u => u.confirmations > 0 && u.block_height > 0);
  const vinCount = Math.max(1, confirmedUtxos.length);
  const voutCount = allocAtoms > 0n ? 2 : 1;
  const varintVin = vinCount < 0xfd ? 1 : 3;
  const varintVout = 1;
  const txBytes = 8 + varintVin + (vinCount * 148) + varintVout + (voutCount * 34);
  const feeAtoms = BigInt(txBytes * 1 + 10);

  const maxAtoms = spendableAtoms > feeAtoms ? spendableAtoms - feeAtoms : 0n;
  const amtInput = document.getElementById('modal-withdraw-amount');
  if (amtInput) {
    amtInput.value = (Number(maxAtoms) / 1e8).toFixed(8);
    validateWithdrawInput();
  }
}

