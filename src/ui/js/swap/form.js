// --- Exchange Spot Trading Inputs & Sliders ---
var activePercent = null;
var selectedTradeNetwork = 'base';

function clearTradePctHint() {
  activePercent = null;
  document.querySelectorAll('.trade-pct-btn').forEach(b => b.classList.remove('active'));
  const hintEl = document.getElementById('trade-pct-hint');
  if (hintEl) hintEl.style.display = 'none';
}

function setTradeNetwork(net) {
  selectedTradeNetwork = net;
  clearTradePctHint();
  const btnBase = document.getElementById('net-btn-base');
  const btnSol = document.getElementById('net-btn-solana');
  if (btnBase) {
    btnBase.classList.toggle('active', net === 'base');
    btnBase.style.color = (net === 'base') ? '#38bdf8' : '#94a3b8';
    btnBase.style.background = (net === 'base') ? 'rgba(56, 189, 248, 0.15)' : 'transparent';
  }
  if (btnSol) {
    btnSol.classList.toggle('active', net === 'solana');
    btnSol.style.color = (net === 'solana') ? '#14F195' : '#94a3b8';
    btnSol.style.background = (net === 'solana') ? 'rgba(20, 241, 149, 0.15)' : 'transparent';
  }
  if (swapDirection === 'buy') {
    const price = parseFloat(document.getElementById('trade-price')?.value) || 0;
    const amountEl = document.getElementById('trade-amount-tru');
    const totalEl = document.getElementById('trade-total-usdc');
    if (amountEl && totalEl) {
      const total = parseFloat(totalEl.value) || 0;
      const maxUsdc = getMaxSpendableUsdc();
      if (total > maxUsdc) {
        totalEl.value = maxUsdc > 0 ? maxUsdc.toFixed(2) : '';
        if (price > 0) amountEl.value = maxUsdc > 0 ? (maxUsdc / price).toFixed(4) : '';
      }
    }
  }
  syncActiveSlider();
  updateAvailableBalanceLabel();
  updateTradeButtonText();
}
window.setTradeNetwork = setTradeNetwork;

function getConfirmedTruAtoms(vault) {
  if (!vault) return 0;
  return (vault.confirmed_atoms !== undefined && vault.confirmed_atoms !== null)
    ? vault.confirmed_atoms
    : (vault.balance_atoms || 0);
}

function getMaxSpendableTru() {
  const confAtoms = Number(typeof vaultData !== 'undefined' ? getConfirmedTruAtoms(vaultData) : 0);
  const allocAtoms = Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_tru_atoms) || 0);
  const maxAtoms = Math.max(0, confAtoms - allocAtoms - 1000); // Spendable confirmed balance minus open sell allocations and 1000 atoms buffer
  return Math.floor((maxAtoms / 1e8) * 10000) / 10000;
}

function getMaxSpendableUsdc() {
  if (selectedTradeNetwork === 'solana') {
    const solUsdcBal = (typeof vaultData !== 'undefined' && vaultData && vaultData.solana_usdc_balance !== undefined) 
      ? vaultData.solana_usdc_balance 
      : (parseFloat(document.getElementById('solana-usdc-balance')?.innerText?.replace(/,/g, '')) || 0);
    const allocSolUsdc = Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_solana_usdc) || 0);
    return Math.max(0, Math.floor(Math.max(0, solUsdcBal - allocSolUsdc) * 100) / 100);
  }
  const usdcBal = (typeof vaultData !== 'undefined' && vaultData && vaultData.base_usdc_balance !== undefined) 
    ? vaultData.base_usdc_balance 
    : (parseFloat(document.getElementById('base-usdc-balance')?.innerText?.replace(/,/g, '')) || 0);
  const allocBaseUsdc = Number((typeof vaultData !== 'undefined' && vaultData && vaultData.allocated_base_usdc) || 0);
  return Math.max(0, Math.floor(Math.max(0, usdcBal - allocBaseUsdc) * 100) / 100); // Exact spendable USDC minus active buy allocations
}

function setSwapDirection(dir) {
  swapDirection = dir;
  clearTradePctHint();

  const btnSell = document.getElementById('dir-sell-tru');
  const btnBuy = document.getElementById('dir-buy-tru');

  if (dir === 'sell') {
    if (btnSell) btnSell.className = "btn-action active btn-tab-sell";
    if (btnBuy) btnBuy.className = "btn-action btn-tab-buy";
  } else {
    if (btnBuy) btnBuy.className = "btn-action active btn-tab-buy";
    if (btnSell) btnSell.className = "btn-action btn-tab-sell";
  }

  // Toggle slider placement: when Buy -> under USDC (Total); when Sell -> under TRU (Amount)
  const sliderTruWrap = document.getElementById('slider-tru-container');
  const sliderUsdcWrap = document.getElementById('slider-usdc-container');
  if (dir === 'sell') {
    if (sliderTruWrap) sliderTruWrap.classList.remove('hidden-slider');
    if (sliderUsdcWrap) sliderUsdcWrap.classList.add('hidden-slider');
  } else {
    if (sliderUsdcWrap) sliderUsdcWrap.classList.remove('hidden-slider');
    if (sliderTruWrap) sliderTruWrap.classList.add('hidden-slider');
  }

  // Auto-clamp any existing input values to the limits of the new direction
  const price = parseFloat(document.getElementById('trade-price')?.value) || 0;
  const amountEl = document.getElementById('trade-amount-tru');
  const totalEl = document.getElementById('trade-total-usdc');
  if (amountEl && totalEl) {
    let amount = parseFloat(amountEl.value) || 0;
    let total = parseFloat(totalEl.value) || 0;

    if (dir === 'sell') {
      const maxTru = getMaxSpendableTru();
      if (amount > maxTru) {
        amount = maxTru;
        amountEl.value = maxTru > 0 ? maxTru.toFixed(4) : '';
        if (price > 0) totalEl.value = (price * amount).toFixed(2);
      }
    } else {
      const maxUsdc = getMaxSpendableUsdc();
      if (total > maxUsdc) {
        total = maxUsdc;
        totalEl.value = maxUsdc > 0 ? maxUsdc.toFixed(2) : '';
        if (price > 0) amountEl.value = (total / price).toFixed(4);
      }
    }
  }

  syncActiveSlider();
  updateTradeButtonText();
}

function onTradePriceInput() {
  const price = parseFloat(document.getElementById('trade-price').value) || 0;
  const hintEl = document.getElementById('trade-pct-hint');
  const amountEl = document.getElementById('trade-amount-tru');
  const totalEl = document.getElementById('trade-total-usdc');

  if (activePercent && swapDirection === 'buy') {
    let total = parseFloat(totalEl.value) || 0;
    const maxUsdc = getMaxSpendableUsdc();
    if (total > maxUsdc) {
      total = maxUsdc;
      totalEl.value = maxUsdc > 0 ? maxUsdc.toFixed(2) : '';
    }
    if (price > 0 && total > 0) {
      const truAmt = total / price;
      amountEl.value = truAmt.toFixed(4);
      if (hintEl && hintEl.style.display !== 'none') {
        hintEl.innerHTML = `${activePercent}% of ${maxUsdc.toFixed(2)} USDC = <strong>${total.toFixed(2)} USDC</strong> (${truAmt.toFixed(4)} TRU)`;
      }
    }
  } else {
    let amount = parseFloat(amountEl.value) || 0;
    if (swapDirection === 'sell') {
      const maxTru = getMaxSpendableTru();
      if (amount > maxTru) {
        amount = maxTru;
        amountEl.value = maxTru > 0 ? maxTru.toFixed(4) : '';
      }
    } else {
      const maxUsdc = getMaxSpendableUsdc();
      if (price > 0 && (amount * price) > maxUsdc) {
        amount = Math.floor((maxUsdc / price) * 10000) / 10000;
        amountEl.value = amount > 0 ? amount.toFixed(4) : '';
      }
    }

    if (price > 0 && amount > 0) {
      totalEl.value = (price * amount).toFixed(2);
    } else if (!(activePercent && swapDirection === 'buy') && (price <= 0 || amount <= 0)) {
      totalEl.value = '';
    }
  }
  syncActiveSlider();
  updateTradeButtonText();
}

function onTradeAmountInput() {
  activePercent = null;
  const hintEl = document.getElementById('trade-pct-hint');
  const price = parseFloat(document.getElementById('trade-price').value) || 0;
  let amount = parseFloat(document.getElementById('trade-amount-tru').value) || 0;
  const totalEl = document.getElementById('trade-total-usdc');

  if (swapDirection === 'sell') {
    const maxTru = getMaxSpendableTru();
    if (amount > maxTru) {
      amount = maxTru;
      document.getElementById('trade-amount-tru').value = maxTru > 0 ? maxTru.toFixed(4) : '';
      if (hintEl) {
        hintEl.style.display = 'block';
        hintEl.style.color = 'var(--tru-gold)';
        hintEl.innerHTML = `Capped to max spendable: <strong>${maxTru.toFixed(4)} TRU</strong> (Balance − 1000 atoms buffer)`;
      }
    } else if (hintEl) {
      hintEl.style.display = 'none';
    }
  } else {
    const maxUsdc = getMaxSpendableUsdc();
    if (price > 0 && (amount * price) > maxUsdc) {
      const maxTru = Math.floor((maxUsdc / price) * 10000) / 10000;
      amount = maxTru;
      document.getElementById('trade-amount-tru').value = maxTru > 0 ? maxTru.toFixed(4) : '';
      if (hintEl) {
        hintEl.style.display = 'block';
        hintEl.style.color = '#5d93ff';
        hintEl.innerHTML = `Capped to available budget: <strong>${maxUsdc.toFixed(2)} USDC</strong> (${maxTru.toFixed(4)} TRU)`;
      }
    } else if (hintEl) {
      hintEl.style.display = 'none';
    }
  }

  if (price > 0 && amount > 0) {
    totalEl.value = (price * amount).toFixed(2);
  } else if (amount === 0) {
    totalEl.value = '';
  }
  syncActiveSlider();
  updateTradeButtonText();
}

function onTradeTotalInput() {
  activePercent = null;
  const hintEl = document.getElementById('trade-pct-hint');

  const price = parseFloat(document.getElementById('trade-price').value) || 0;
  let total = parseFloat(document.getElementById('trade-total-usdc').value) || 0;
  const amountEl = document.getElementById('trade-amount-tru');

  if (swapDirection === 'buy') {
    const maxUsdc = getMaxSpendableUsdc();
    if (total > maxUsdc) {
      total = maxUsdc;
      document.getElementById('trade-total-usdc').value = maxUsdc > 0 ? maxUsdc.toFixed(2) : '';
      if (hintEl) {
        hintEl.style.display = 'block';
        hintEl.style.color = '#5d93ff';
        hintEl.innerHTML = `Capped to available USDC balance: <strong>${maxUsdc.toFixed(2)} USDC</strong>`;
      }
    } else if (hintEl) {
      hintEl.style.display = 'none';
    }
  } else {
    const maxTru = getMaxSpendableTru();
    const maxTotalUsdc = price > 0 ? (maxTru * price) : 0;
    if (price > 0 && total > maxTotalUsdc) {
      total = maxTotalUsdc;
      document.getElementById('trade-total-usdc').value = maxTotalUsdc > 0 ? maxTotalUsdc.toFixed(2) : '';
      if (hintEl) {
        hintEl.style.display = 'block';
        hintEl.style.color = 'var(--tru-gold)';
        hintEl.innerHTML = `Capped to max spendable: <strong>${maxTru.toFixed(4)} TRU</strong> ($${maxTotalUsdc.toFixed(2)} USDC)`;
      }
    } else if (hintEl) {
      hintEl.style.display = 'none';
    }
  }

  if (price > 0 && total > 0) {
    amountEl.value = (total / price).toFixed(4);
  } else if (total === 0) {
    amountEl.value = '';
  }
  syncActiveSlider();
  updateTradeButtonText();
}

function updateSliderVisuals(sliderId, pct) {
  const el = document.getElementById(sliderId);
  if (el) {
    el.value = pct;
    el.style.setProperty('--slider-pct', `${pct}%`);
    const container = el.closest('.trade-slider-container');
    if (container) {
      container.querySelectorAll('.slider-mark').forEach(m => {
        const markVal = parseInt(m.innerText);
        if (markVal === pct) {
          m.classList.add('active');
        } else {
          m.classList.remove('active');
        }
      });
    }
  }
}

function onSliderUsdcInput(val) {
  const pct = parseInt(val) || 0;
  updateSliderVisuals('trade-slider-usdc', pct);
  setTradePercent(pct);
}

function onSliderTruInput(val) {
  const pct = parseInt(val) || 0;
  updateSliderVisuals('trade-slider-tru', pct);
  setTradePercent(pct);
}

function snapSliderUsdc(pct) {
  updateSliderVisuals('trade-slider-usdc', pct);
  setTradePercent(pct);
}

function snapSliderTru(pct) {
  updateSliderVisuals('trade-slider-tru', pct);
  setTradePercent(pct);
}

function syncActiveSlider() {
  if (swapDirection === 'sell') {
    const spendable = getMaxSpendableTru();
    const amt = parseFloat(document.getElementById('trade-amount-tru')?.value) || 0;
    const pct = spendable > 0 ? Math.min(100, Math.max(0, Math.round((amt / spendable) * 100))) : 0;
    updateSliderVisuals('trade-slider-tru', pct);
  } else {
    const usdcBal = getMaxSpendableUsdc();
    const total = parseFloat(document.getElementById('trade-total-usdc')?.value) || 0;
    const pct = usdcBal > 0 ? Math.min(100, Math.max(0, Math.round((total / usdcBal) * 100))) : 0;
    updateSliderVisuals('trade-slider-usdc', pct);
  }
}

