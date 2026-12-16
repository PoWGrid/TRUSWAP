// --- Take Order Modal & Autonomous Execution ---
var currentTakeOrder = null;

async function executeTakeSellOrderDirect(order) {
  currentTakeOrder = order;
  if (typeof confirmExecuteTakeSwap === 'function') {
    await confirmExecuteTakeSwap();
  }
}

function findOrderInMap(hashOrId) {
  if (!hashOrId) return null;
  const direct = ordersMap.get(hashOrId);
  if (direct) return direct;
  const clean = String(hashOrId).replace(/^0x/i, '').toLowerCase();
  const byClean = ordersMap.get(clean);
  if (byClean) return byClean;
  for (const [k, v] of ordersMap.entries()) {
    const vId = String((v && v.id) || '').replace(/^0x/i, '').toLowerCase();
    const vHash = String((v && v.hash160) || '').replace(/^0x/i, '').toLowerCase();
    if (String(k).replace(/^0x/i, '').toLowerCase() === clean || vId === clean || vHash === clean) {
      return v;
    }
  }
  return null;
}

async function takeOrder(hash160Hex) {
  let order = findOrderInMap(hash160Hex);
  if (!order && typeof fetchOrderbookFromApi === 'function') {
    await fetchOrderbookFromApi();
    order = findOrderInMap(hash160Hex);
  }

  if (!order) {
    showToast("Order not found or has expired.", "warning");
    return;
  }

  if (!order.usdcAmount || order.usdcAmount <= 0) {
    order.usdcAmount = Math.max(0.01, (order.price > 0 ? order.price : 1.0) * order.truAmount);
  }

  currentTakeOrder = order;
  const modal = document.getElementById('modal-take-order');
  if (!modal) {
    executeTakeSellOrderDirect(order);
    return;
  }

  const isMakerSelling = (order.side === 'SELL_TRU' || order.side === 'SellTruForBaseUsdc' || order.side === 2);
  const isSolana = !!(order.isFundedOnSolana || (order.sourceChain && order.sourceChain.toLowerCase().includes('solana')) || order.counterChain === 'solana');
  const netName = isSolana ? "SOLANA" : "BASE";
  const modalTitle = document.getElementById('take-modal-title');
  const payLabel = document.getElementById('take-modal-pay-label');
  const payAmount = document.getElementById('take-modal-pay-amount');
  const recvLabel = document.getElementById('take-modal-receive-label');
  const recvAmount = document.getElementById('take-modal-receive-amount');
  const btnTakeText = document.getElementById('btn-take-swap-text');
  const btnConfirm = document.getElementById('btn-confirm-take-swap');
  const statusBox = document.getElementById('take-modal-status-box');
  const statusText = document.getElementById('take-modal-status-text');

  if (isMakerSelling) {
    if (modalTitle) modalTitle.innerText = "Buy TRU";
    if (payLabel) payLabel.innerText = `YOU SEND (USDC ON ${netName})`;
    if (payAmount) payAmount.innerText = `${order.usdcAmount.toFixed(2)} USDC`;
    if (recvLabel) recvLabel.innerText = "YOU RECEIVE (TRU)";
    if (recvAmount) recvAmount.innerText = `${order.truAmount.toFixed(4)} TRU`;
    if (btnTakeText) btnTakeText.innerText = `Buy ${order.truAmount.toFixed(4)} TRU`;
  } else {
    if (modalTitle) modalTitle.innerText = "Sell TRU";
    if (payLabel) payLabel.innerText = "YOU SEND (TRU)";
    if (payAmount) payAmount.innerText = `${order.truAmount.toFixed(4)} TRU`;
    if (recvLabel) recvLabel.innerText = `YOU RECEIVE (USDC ON ${netName})`;
    if (recvAmount) recvAmount.innerText = `${order.usdcAmount.toFixed(2)} USDC`;
    if (btnTakeText) btnTakeText.innerText = `Sell ${order.truAmount.toFixed(4)} TRU`;
  }

  const beneficiary = (isSolana && order.makerSolanaAddress) ? order.makerSolanaAddress : (order.makerBaseAddress || "—");
  const elBen = document.getElementById('take-modal-beneficiary');
  if (elBen) {
    elBen.innerText = beneficiary;
    elBen.title = beneficiary;
  }
  
  const vAddr = (typeof vaultData !== 'undefined' && vaultData)
    ? (isMakerSelling
      ? (vaultData.address || "Local Vault")
      : (isSolana ? (vaultData.solana_address || "Local Vault") : (vaultData.base_address || "Local Vault")))
    : "Local Vault";
  const elVAddr = document.getElementById('take-modal-vault-addr');
  if (elVAddr) {
    elVAddr.innerText = vAddr;
    elVAddr.title = vAddr;
  }

  const hLock = order.hash160 || order.hash160_hex || "0x0";
  const elHLock = document.getElementById('take-modal-hashlock');
  if (elHLock) {
    elHLock.innerText = `0x${hLock.slice(0, 10)}...${hLock.slice(-8)}`;
    elHLock.title = `0x${hLock}`;
  }

  const rate = (order.truAmount > 0) ? (order.usdcAmount / order.truAmount).toFixed(4) : "1.0000";
  const elRate = document.getElementById('take-modal-rate');
  if (elRate) {
    elRate.innerText = `1 TRU = ${rate} USDC`;
  }

  const rawUsdc = isSolana
    ? ((typeof vaultData !== 'undefined' && vaultData && vaultData.solana_usdc_balance !== undefined) ? vaultData.solana_usdc_balance : 0)
    : ((typeof vaultData !== 'undefined' && vaultData && vaultData.base_usdc_balance !== undefined) ? vaultData.base_usdc_balance : 0);
  const allocUsdc = isSolana
    ? Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_solana_usdc) || 0)
    : Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_base_usdc) || 0);
  const availUsdc = Math.max(0, rawUsdc - allocUsdc);
  const rawGas = isSolana
    ? ((typeof vaultData !== 'undefined' && vaultData && vaultData.solana_sol_balance !== undefined) ? vaultData.solana_sol_balance : 0)
    : ((typeof vaultData !== 'undefined' && vaultData && vaultData.base_eth_balance !== undefined) ? vaultData.base_eth_balance : 0);
  const allocGas = isSolana
    ? Number((typeof vaultData !== 'undefined' && vaultData && vaultData.reserved_solana_sol) || 0)
    : Number((typeof vaultData !== 'undefined' && vaultData && vaultData.reserved_base_eth) || 0);
  const availGas = Math.max(0, rawGas - allocGas);
  const gasSymbol = isSolana ? "SOL" : "ETH";
  const minGasBuffer = isSolana ? 0.0055 : 0.00003;
  const minClaimGasBuffer = isSolana ? 0.0009 : 0.00002;
  const confAtoms = Number(typeof vaultData !== 'undefined' ? getConfirmedTruAtoms(vaultData) : 0);
  const allocTruAtoms = Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_tru_atoms) || 0);
  const availTru = Math.max(0, confAtoms - allocTruAtoms) / 1e8;
  const requiredTruFee = 0.000005;

  let canTake = true;
  let takeDisabledReason = '';

  if (isMakerSelling) {
    if (order.usdcAmount > availUsdc) {
      canTake = false;
      takeDisabledReason = `Insufficient USDC (${availUsdc.toFixed(2)} available, need ${order.usdcAmount.toFixed(2)})`;
    } else if (availGas < minGasBuffer) {
      canTake = false;
      takeDisabledReason = `Insufficient ${isSolana ? 'Solana' : 'Base'} ${gasSymbol} for Gas (<${minGasBuffer.toFixed(isSolana ? 4 : 5)} ${gasSymbol}, have ${availGas.toFixed(isSolana ? 4 : 5)})`;
    }
  } else {
    if (order.truAmount + requiredTruFee > availTru) {
      canTake = false;
      takeDisabledReason = `Insufficient TRU (${availTru.toFixed(4)} available, need ${(order.truAmount + requiredTruFee).toFixed(4)})`;
    } else if (availGas < minClaimGasBuffer) {
      canTake = false;
      takeDisabledReason = `Insufficient ${isSolana ? 'Solana' : 'Base'} ${gasSymbol} for Gas (<${minClaimGasBuffer.toFixed(isSolana ? 4 : 5)} ${gasSymbol}, have ${availGas.toFixed(isSolana ? 4 : 5)})`;
    }
  }

  if (btnConfirm) {
    btnConfirm.disabled = !canTake;
  }
  if (!canTake && btnTakeText) {
    btnTakeText.innerText = takeDisabledReason;
  } else if (btnTakeText) {
    btnTakeText.innerText = isMakerSelling ? `Buy ${order.truAmount.toFixed(4)} TRU` : `Sell ${order.truAmount.toFixed(4)} TRU`;
  }

  if (!canTake && statusBox && statusText) {
    statusBox.style.display = 'block';
    statusBox.style.background = 'rgba(239, 68, 68, 0.12)';
    statusBox.style.color = '#f87171';
    statusBox.style.border = '1px solid rgba(239, 68, 68, 0.3)';
    statusText.innerText = `${takeDisabledReason}. Please deposit funds into your vault first.`;
  } else if (statusBox) {
    statusBox.style.display = 'none';
  }

  document.body.classList.add('modal-open');
  modal.classList.add('open');
  modal.style.display = 'flex';
}

function closeTakeOrderModal() {
  const modal = document.getElementById('modal-take-order');
  if (modal) {
    modal.classList.remove('open');
    modal.style.display = 'none';
  }
  document.body.classList.remove('modal-open');
  currentTakeOrder = null;
}

async function confirmExecuteTakeSwap() {
  if (!currentTakeOrder) return;
  const order = currentTakeOrder;

  const btnConfirm = document.getElementById('btn-confirm-take-swap');
  const btnText = document.getElementById('btn-take-swap-text');
  const statusBox = document.getElementById('take-modal-status-box');
  const statusText = document.getElementById('take-modal-status-text');

  const setModalStatus = (msg, isError = false) => {
    if (statusBox && statusText) {
      statusBox.style.display = 'block';
      statusBox.style.background = isError ? 'rgba(239, 68, 68, 0.12)' : '';
      statusBox.style.color = isError ? '#f87171' : '';
      statusBox.style.border = isError ? '1px solid rgba(239, 68, 68, 0.3)' : '';
      statusText.innerText = msg;
    } else if (typeof showToast === 'function') {
      showToast(msg, isError ? 'error' : 'info');
    }
  };

  const isMakerSelling = (order.side === 'SELL_TRU' || order.side === 'SellTruForBaseUsdc' || order.side === 2);
  const defaultBtnText = isMakerSelling ? `Buy ${order.truAmount.toFixed(4)} TRU` : `Sell ${order.truAmount.toFixed(4)} TRU`;

  try {
    if (btnConfirm) btnConfirm.disabled = true;
    if (btnText) btnText.innerText = 'Initiating Autonomous Swap...';
    setModalStatus('Submitting order take request to daemon...');

    const payload = {
      hash160: order.hash160 || order.hash160_hex || '',
      order_id: order.id || order.order_id || ''
    };

    const data = await sendSocketAction('take_order', payload);
    if (!data.success) {
      throw new Error(data.error || 'Failed to take order');
    }

    const netName = (typeof isSolanaOrder === 'function' && isSolanaOrder(order))
      ? 'Solana'
      : (typeof BASE_NETWORK_NAME !== 'undefined' ? BASE_NETWORK_NAME : 'Base');
    setModalStatus(
      isMakerSelling
        ? 'Swap initiated! Moved to In-Progress tracker: awaiting seller TRU HTLC & confirmations (0/6)...'
        : `Swap initiated! Moved to In-Progress tracker: awaiting buyer USDC HTLC lock on ${netName}...`
    );

    if (typeof registerPendingTakeSwap === 'function') {
      registerPendingTakeSwap(order);
    }

    setTimeout(() => {
      closeTakeOrderModal();
      if (typeof showToast === 'function') {
        showToast(data.message || 'Swap taken successfully!');
      }
    }, 1200);

  } catch (err) {
    console.error('Take swap error:', err);
    const errMsg = err.reason || err.message || String(err);
    setModalStatus('Take Swap failed: ' + errMsg, true);
    if (statusBox && typeof showMiniAlert === 'function') {
      showMiniAlert('Take Swap failed: ' + errMsg, 'Error', 'error');
    }
    if (btnConfirm) btnConfirm.disabled = false;
    if (btnText) btnText.innerText = defaultBtnText;
  }
}

