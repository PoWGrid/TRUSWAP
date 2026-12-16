// --- Order Entry, Pricing & Initiation ---

function setTradePercent(pct) {
  activePercent = pct;
  const priceEl = document.getElementById('trade-price');
  let price = parseFloat(priceEl?.value) || 0;
  if (priceEl && price <= 0) {
    priceEl.value = '1.0000';
    price = 1.0;
  }
  const hintEl = document.getElementById('trade-pct-hint');

  if (swapDirection === 'sell') {
    updateSliderVisuals('trade-slider-tru', pct);
    const spendable = getMaxSpendableTru();
    const amt = spendable * (pct / 100);
    const safeAmt = (Math.floor(amt * 10000) / 10000).toFixed(4);
    document.getElementById('trade-amount-tru').value = safeAmt;
    const totalUsdc = (price > 0) ? (Number(safeAmt) * price) : 0;
    if (price > 0) {
      document.getElementById('trade-total-usdc').value = totalUsdc.toFixed(2);
    }
    if (hintEl) {
      hintEl.style.display = 'block';
      hintEl.style.color = '#fbbf24';
      hintEl.innerHTML = `${pct}% of ${spendable.toFixed(4)} TRU = <strong>${safeAmt} TRU</strong> ($${totalUsdc.toFixed(2)} USDC)`;
    }
  } else {
    updateSliderVisuals('trade-slider-usdc', pct);
    const usdcBal = getMaxSpendableUsdc();
    const totalUsdc = usdcBal * (pct / 100);
    document.getElementById('trade-total-usdc').value = totalUsdc.toFixed(2);
    const truAmt = price > 0 ? (totalUsdc / price) : 0;
    if (price > 0) {
      document.getElementById('trade-amount-tru').value = truAmt.toFixed(4);
    }
    if (hintEl) {
      hintEl.style.display = 'block';
      hintEl.style.color = '#38bdf8';
      hintEl.innerHTML = `${pct}% of ${usdcBal.toFixed(2)} USDC = <strong>${totalUsdc.toFixed(2)} USDC</strong> (${truAmt.toFixed(4)} TRU)`;
    }
  }
  updateTradeButtonText();
}

function fillBestPrice() {
  const wantSolana = (typeof selectedTradeNetwork !== 'undefined' && selectedTradeNetwork === 'solana');
  const seenOrderKeys = new Set();
  const allOrders = [];
  for (const o of ordersMap.values()) {
    if (!o || !o.isLive) continue;
    if (typeof isSolanaOrder === 'function' && isSolanaOrder(o) !== wantSolana) continue;
    const cleanHash = (o.hash160 || '').replace(/^0x/, '').toLowerCase();
    const uid = cleanHash || o.id;
    if (!uid || seenOrderKeys.has(uid)) continue;
    seenOrderKeys.add(uid);
    allOrders.push(o);
  }
  if (swapDirection === 'buy') {
    const asks = allOrders.filter(o => o.side === 'SELL_TRU');
    if (asks.length > 0) {
      asks.sort((a, b) => ((a.usdcAmount / a.truAmount) - (b.usdcAmount / b.truAmount)));
      const p = (asks[0].usdcAmount / asks[0].truAmount);
      if (p > 0) document.getElementById('trade-price').value = p.toFixed(4);
    }
  } else {
    const bids = allOrders.filter(o => o.side === 'BUY_TRU');
    if (bids.length > 0) {
      bids.sort((a, b) => ((b.usdcAmount / b.truAmount) - (a.usdcAmount / a.truAmount)));
      const p = (bids[0].usdcAmount / bids[0].truAmount);
      if (p > 0) document.getElementById('trade-price').value = p.toFixed(4);
    }
  }
  onTradePriceInput();
}

function fillTradeForm(price, amount, side, network) {
  if ((network === 'solana' || network === 'base') && typeof setTradeNetwork === 'function') {
    setTradeNetwork(network);
  }
  if (price && price > 0) {
    const priceEl = document.getElementById('trade-price');
    if (priceEl) priceEl.value = Number(price).toFixed(4);
  }
  if (amount && amount > 0) {
    const amtEl = document.getElementById('trade-amount-tru');
    if (amtEl) amtEl.value = Number(amount).toFixed(4);
  }
  const p = parseFloat(document.getElementById('trade-price')?.value) || 0;
  const a = parseFloat(document.getElementById('trade-amount-tru')?.value) || 0;
  const totalEl = document.getElementById('trade-total-usdc');
  if (totalEl && p > 0 && a > 0) {
    totalEl.value = (p * a).toFixed(2);
  }
  if (side) {
    setSwapDirection(side);
  } else {
    updateTradeButtonText();
  }
}

function updateTradeButtonText() {
  const mainBtn = document.getElementById('btn-initiate-swap');
  if (!mainBtn) return;
  const price = parseFloat(document.getElementById('trade-price')?.value) || 0;
  const amount = parseFloat(document.getElementById('trade-amount-tru')?.value) || 0;
  const total = parseFloat(document.getElementById('trade-total-usdc')?.value) || 0;

  const isSolana = (selectedTradeNetwork === 'solana');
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
  const confAtoms = Number(typeof vaultData !== 'undefined' ? getConfirmedTruAtoms(vaultData) : 0);
  const allocTruAtoms = Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_tru_atoms) || 0);
  const availTru = Math.max(0, confAtoms - allocTruAtoms) / 1e8;
  const requiredTruFee = 0.00001; // 1000 atoms fee buffer matching server validate_sell_balance & slider max

  if (swapDirection === 'buy') {
    mainBtn.className = "btn-action btn-swap-buy";
    const minGasBuffer = isSolana ? 0.0055 : 0.00003;
    const gasSymbol = isSolana ? "SOL" : "ETH";
    const netName = isSolana ? "Solana" : "Base";
    if (price <= 0 || amount <= 0 || total <= 0) {
      mainBtn.disabled = true;
      mainBtn.innerText = "Enter Amount & Price";
      mainBtn.title = "Please enter both TRU amount and price";
    } else if (total > availUsdc) {
      mainBtn.disabled = true;
      mainBtn.innerText = `Insufficient USDC (${availUsdc.toFixed(2)} avail)`;
      mainBtn.title = `Your ${netName} Vault has ${availUsdc.toFixed(2)} USDC, but this order requires ${total.toFixed(2)} USDC`;
    } else if (availGas < minGasBuffer) {
      mainBtn.disabled = true;
      mainBtn.innerText = `Insufficient ${gasSymbol} for Gas (<${minGasBuffer.toFixed(isSolana ? 4 : 5)})`;
      mainBtn.title = `Estimated ~${minGasBuffer.toFixed(isSolana ? 4 : 5)} ${gasSymbol} required for ${netName} network gas/rent (vault has ${availGas.toFixed(isSolana ? 4 : 5)} ${gasSymbol})`;
    } else {
      mainBtn.disabled = false;
      mainBtn.innerText = `Buy ${amount.toFixed(4)} TRU (${total.toFixed(2)} USDC)`;
      mainBtn.title = "Place Buy order in orderbook";
    }
  } else {
    mainBtn.className = "btn-action btn-swap-sell";
    const minClaimGasBuffer = isSolana ? 0.0009 : 0.00002;
    const gasSymbol = isSolana ? "SOL" : "ETH";
    const netName = isSolana ? "Solana" : "Base";
    if (price <= 0 || amount <= 0 || total <= 0) {
      mainBtn.disabled = true;
      mainBtn.innerText = "Enter Amount & Price";
      mainBtn.title = "Please enter both TRU amount and price";
    } else if (amount + requiredTruFee > availTru) {
      mainBtn.disabled = true;
      mainBtn.innerText = `Insufficient TRU (${availTru.toFixed(4)} avail)`;
      mainBtn.title = `Spendable TRU: ${availTru.toFixed(4)} TRU, but order requires ${amount.toFixed(4)} TRU + ~0.00001 fee buffer (1000 atoms)`;
    } else if (availGas < minClaimGasBuffer) {
      mainBtn.disabled = true;
      mainBtn.innerText = `Insufficient ${gasSymbol} for Gas (<${minClaimGasBuffer.toFixed(isSolana ? 4 : 5)})`;
      mainBtn.title = `Estimated ~${minClaimGasBuffer.toFixed(isSolana ? 4 : 5)} ${gasSymbol} required to claim USDC on ${netName} (vault has ${availGas.toFixed(isSolana ? 4 : 5)} ${gasSymbol})`;
    } else {
      mainBtn.disabled = false;
      mainBtn.innerText = `Sell ${amount.toFixed(4)} TRU (${total.toFixed(2)} USDC)`;
      mainBtn.title = "Place Sell order in orderbook";
    }
  }
  updateAvailableBalanceLabel();
}

function updateAvailableBalanceLabel() {
  const el = document.getElementById('trade-available-balance');
  if (!el) return;
  el.textContent = '';
  const prefix = document.createElement('span');
  prefix.textContent = 'Available:';
  const strong = document.createElement('strong');
  strong.style.margin = '0 4px';
  const suffix = document.createElement('span');

  if (swapDirection === 'buy') {
    if (selectedTradeNetwork === 'solana') {
      const rawSolUsdc = (vaultData && vaultData.solana_usdc_balance !== undefined)
        ? Number(vaultData.solana_usdc_balance)
        : (parseFloat(document.getElementById('solana-usdc-balance')?.innerText) || 0);
      const spendableSolUsdc = Math.max(0, rawSolUsdc - Number(vaultData?.allocated_solana_usdc || 0));
      strong.style.color = '#14F195';
      strong.textContent = `${spendableSolUsdc.toFixed(2)} USDC`;
      suffix.style.color = '#c084fc';
      suffix.textContent = '(Solana Vault)';
    } else {
      const rawBaseUsdc = (vaultData && vaultData.base_usdc_balance !== undefined)
        ? Number(vaultData.base_usdc_balance)
        : (parseFloat(document.getElementById('base-usdc-balance')?.innerText) || 0);
      const spendableBaseUsdc = Math.max(0, rawBaseUsdc - Number(vaultData?.allocated_base_usdc || 0));
      strong.style.color = '#38bdf8';
      strong.textContent = `${spendableBaseUsdc.toFixed(2)} USDC`;
      suffix.style.color = '#fbbf24';
      suffix.textContent = '(Base Vault)';
    }
  } else {
    const confAtoms = Number(typeof vaultData !== 'undefined' ? getConfirmedTruAtoms(vaultData) : 0);
    const allocAtoms = Number(vaultData?.allocated_tru_atoms || 0);
    const truBal = (Math.max(0, confAtoms - allocAtoms) / 1e8).toFixed(4);
    strong.style.color = 'var(--tru-gold)';
    strong.textContent = `${truBal} TRU`;
    suffix.style.color = '#fbbf24';
    suffix.textContent = '(TRU Vault)';
  }
  el.appendChild(prefix);
  el.appendChild(strong);
  el.appendChild(suffix);
}

async function initiateHtlcOffer() {
  const price = parseFloat(document.getElementById('trade-price').value) || 0;
  const truAmt = parseFloat(document.getElementById('trade-amount-tru').value) || 0;
  const usdcAmt = parseFloat(document.getElementById('trade-total-usdc').value) || (price * truAmt);

  if (price <= 0 || truAmt <= 0 || usdcAmt <= 0) {
    showToast("Please specify both Price and Amount (TRU) for your order.", "warning");
    return;
  }

  if (swapDirection === 'sell') {
    const confAtoms = BigInt(getConfirmedTruAtoms(vaultData));
    const allocAtoms = BigInt(vaultData.allocated_tru_atoms || 0);
    const spendableAtoms = confAtoms > allocAtoms ? confAtoms - allocAtoms : 0n;
    const requiredFeeAtoms = 1000n;
    const neededAtoms = BigInt(Math.floor(truAmt * 1e8)) + requiredFeeAtoms;
    if (neededAtoms > spendableAtoms) {
      showToast(`Insufficient spendable TRU balance. Available (excl. open sell orders & 0.00001 fee buffer): ${(Number(spendableAtoms > requiredFeeAtoms ? spendableAtoms - requiredFeeAtoms : 0n)/1e8).toFixed(8)} TRU.`, "warning");
      return;
    }
  } else {
    const isSol = (selectedTradeNetwork === 'solana');
    const rawUsdc = isSol
      ? ((vaultData && vaultData.solana_usdc_balance !== undefined) ? vaultData.solana_usdc_balance : 0)
      : ((vaultData && vaultData.base_usdc_balance !== undefined) ? vaultData.base_usdc_balance : 0);
    const allocUsdc = isSol
      ? Number(vaultData?.allocated_solana_usdc || 0)
      : Number(vaultData?.allocated_base_usdc || 0);
    const availUsdc = Math.max(0, rawUsdc - allocUsdc);
    if (usdcAmt > availUsdc + 1e-6) {
      showToast(`Insufficient spendable ${isSol ? 'Solana' : 'Base'} Vault USDC balance. Available: ${availUsdc.toFixed(2)} USDC, Requested: ${usdcAmt.toFixed(2)} USDC.`, "warning");
      return;
    }
  }

  const btn = document.getElementById('btn-initiate-swap');
  if (btn) {
    btn.disabled = true;
    btn.innerText = "Placing Order...";
  }

  try {
    const isSolTrade = (selectedTradeNetwork === 'solana');
    const data = await sendSocketAction('create_order', {
      side: swapDirection === 'sell' ? 'SELL_TRU' : 'BUY_TRU',
      amount_tru: truAmt,
      amount_usdc: usdcAmt,
      timelock_hours: 24,
      maker_base_address: (!isSolTrade && vaultData && vaultData.base_address) ? vaultData.base_address : null,
      maker_solana_address: (isSolTrade && vaultData && vaultData.solana_address) ? vaultData.solana_address : null,
      counter_chain: isSolTrade ? 'solana' : 'base',
    });

    if (data.success) {
      showToast(`✓ Order placed in book! Hash160: 0x${data.hash160.slice(0, 8)}...`);
      if (typeof addMyCreatedOrder === 'function') {
        addMyCreatedOrder(data.hash160, data.swap_id);
      }
      if (typeof renderOrderbook === 'function') {
        renderOrderbook();
      }

      document.getElementById('trade-amount-tru').value = '';
      document.getElementById('trade-total-usdc').value = '';
      if (typeof clearTradePctHint === 'function') {
        clearTradePctHint();
      }
      if (typeof syncActiveSlider === 'function') {
        syncActiveSlider();
      }
      updateTradeButtonText();
    } else {
      showToast("Failed to place order: " + (data.error || "Unknown error"), "error");
    }
  } catch (err) {
    showToast("Error placing order: " + err.message, "error");
  } finally {
    if (btn) {
      btn.disabled = false;
      updateTradeButtonText();
    }
  }
}

