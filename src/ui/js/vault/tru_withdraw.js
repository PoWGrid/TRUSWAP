async function submitVaultWithdraw() {
  const dest = document.getElementById('modal-withdraw-dest').value.trim();
  const amt = parseFloat(document.getElementById('modal-withdraw-amount').value) || 0;
  const statusBox = document.getElementById('modal-withdraw-status');
  const btn = document.getElementById('btn-modal-do-withdraw');

  if (!dest || amt <= 0) {
    if (typeof showToast === 'function') showToast("Please enter a valid destination address and amount > 0 TRU", "warning");
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = "Please enter a valid destination address and amount greater than 0 TRU";
    }
    return;
  }

  const ownTruAddr = (typeof vaultData !== 'undefined' && vaultData && vaultData.address) ? String(vaultData.address).trim() : '';
  if (ownTruAddr && !ownTruAddr.includes('Detecting') && dest === ownTruAddr) {
    if (typeof showToast === 'function') showToast("Cannot withdraw to the same active TRU wallet address", "warning");
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = "Cannot withdraw to the same active TRU wallet address";
    }
    if (btn) btn.disabled = true;
    return;
  }

  const allocAtoms = typeof getAllocatedTruAtoms === 'function' ? getAllocatedTruAtoms() : BigInt((vaultData && vaultData.allocated_tru_atoms) || 0);
  const spendableAtoms = typeof getSpendableTruAtoms === 'function'
    ? getSpendableTruAtoms()
    : BigInt(vaultData.confirmed_atoms !== undefined ? vaultData.confirmed_atoms : (vaultData.balance_atoms || 0));
  const amtAtoms = BigInt(Math.round(amt * 1e8));
  const calc = calculateExactFee(amt);
  if (amtAtoms + calc.feeAtoms > spendableAtoms) {
    const unconfAtoms = BigInt(vaultData.unconfirmed_atoms || 0);
    const errMsg = allocAtoms > 0n
      ? `${(Number(allocAtoms) / 1e8).toFixed(4)} TRU is locked by active sell orders/swaps. Spendable: ${(Number(spendableAtoms) / 1e8).toFixed(8)} TRU.`
      : (unconfAtoms > 0n
        ? "Cannot spend unconfirmed coins from mempool. Please wait for block confirmation (~60s)."
        : "Insufficient confirmed balance for this withdrawal amount + network fee.");
    if (typeof showToast === 'function') showToast(errMsg, "warning");
    if (statusBox) {
      statusBox.dataset.statusType = 'validation-error';
      statusBox.style.display = 'block';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = errMsg;
    }
    return;
  }

  btn.disabled = true;
  btn.innerText = "Broadcasting withdrawal...";
  statusBox.dataset.statusType = 'pending';
  statusBox.style.display = 'block';
  statusBox.style.background = 'rgba(0, 240, 255, 0.08)';
  statusBox.style.color = 'var(--accent-cyan)';
  statusBox.style.border = '1px solid rgba(0, 240, 255, 0.3)';
  statusBox.textContent = "Signing & relaying transaction...";
  setTimeout(() => {
    try { statusBox.scrollIntoView({ behavior: 'smooth', block: 'nearest' }); } catch (e) {}
  }, 50);

  if (!ws || ws.readyState !== WebSocket.OPEN) {
    if (typeof showToast === 'function') showToast("WebSocket is not connected.", "error");
    if (statusBox) {
      statusBox.dataset.statusType = 'tx-error';
      statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
      statusBox.style.color = '#f87171';
      statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
      statusBox.textContent = "WebSocket is not connected.";
    }
    btn.disabled = false;
    btn.innerText = "Broadcast Withdrawal";
    return;
  }

  const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
  ws.send(JSON.stringify({
    action: "req_withdraw",
    token: tok,
    destination: dest,
    amount_tru: amt
  }));
}

function copyTruAddress() {
  const addr = (vaultData && vaultData.address) ? vaultData.address : document.getElementById('tru-vault-address').innerText;
  if (addr && !addr.includes('Detecting')) {
    copyToClipboard(addr.trim(), "✓ TRU Address copied to clipboard!");
  }
}

function copyBaseAddress() {
  const addr = (vaultData && vaultData.base_address) ? vaultData.base_address : (document.getElementById('base-wallet-address') ? document.getElementById('base-wallet-address').innerText : '');
  if (addr && !addr.includes('Detecting')) {
    copyToClipboard(addr.trim(), "✓ Base Address copied!");
  }
}

function copySolanaAddress() {
  const el = document.getElementById('solana-wallet-address');
  const addr = (vaultData && vaultData.solana_address) ? vaultData.solana_address : (el ? el.innerText : '');
  if (addr && !addr.includes('Detecting')) {
    copyToClipboard(addr.trim(), "✓ Solana Address copied!");
  }
}

let baseWithdrawAsset = 'USDC';
let baseQrRenderedForAddr = '';
let baseExportRevealed = { priv: false, mnemonic: false };
let currentBaseGasEstimate = null;
let _baseGasFetchSeq = 0;

async function fetchBaseGasEstimate() {
  const reqSeq = ++_baseGasFetchSeq;
  const reqAsset = baseWithdrawAsset;
  const gasSpan = document.getElementById('base-withdraw-gas-fee');
  try {
    if (typeof sendSocketAction === 'function') {
      const data = await sendSocketAction('get_base_gas_estimate', { asset: reqAsset });
      if (reqSeq !== _baseGasFetchSeq || reqAsset !== baseWithdrawAsset) {
        return;
      }
      if (data && (data.status === 'ok' || data.total_fee_eth !== undefined)) {
        currentBaseGasEstimate = data;
        if (gasSpan) {
          gasSpan.innerText = data.formatted_fee || `~${Number(data.total_fee_eth).toFixed(6)} ETH`;
          gasSpan.title = `L2 Gas Price: ${(data.gas_price_gwei || 0).toFixed(3)} Gwei | Gas Limit: ${data.gas_limit || 0} | L1 Fee: ~${(data.l1_fee_eth || 0).toFixed(8)} ETH`;
        }
      }
    }
  } catch (e) {
    if (reqSeq !== _baseGasFetchSeq) return;
    console.warn("Failed to fetch Base gas estimate over socket:", e);
    if (gasSpan && !currentBaseGasEstimate) {
      gasSpan.innerText = "~0.000008 ETH (~0.007 Gwei)";
    }
  } finally {
    if (reqSeq === _baseGasFetchSeq) {
      validateBaseWithdrawInput();
    }
  }
}

