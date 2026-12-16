function renderAutomationTimeline(s) {
  const stepsContainer = document.getElementById('audit-timeline-steps');
  if (!stepsContainer) return;

  s = s || {};
  const cleanH = String(s.hash160_hex || activeAuditModalHash || '').replace(/^0x/, '').toLowerCase();
  const shortH = cleanH.slice(0, 8);

  const isSolana = Boolean(
    (s.chain && s.chain.toLowerCase().includes('solana')) ||
    (s.counter_chain && s.counter_chain.toLowerCase().includes('solana')) ||
    (s.source_chain && s.source_chain.toLowerCase().includes('solana')) ||
    (s.solana_swap_id && s.solana_swap_id.length > 0) ||
    (s.taker_base && !s.taker_base.startsWith('0x') && s.taker_base.length > 25) ||
    (s.beneficiary && !s.beneficiary.startsWith('0x') && s.beneficiary.length > 25) ||
    (s.maker_solana_address && s.maker_solana_address.length > 25) ||
    (s.taker_solana_address && s.taker_solana_address.length > 25)
  );
  const targetNetworkName = isSolana ? 'Solana' : BASE_NETWORK_NAME;
  const contractLabel = isSolana ? 'Solana HTLC Program' : `${BASE_NETWORK_NAME} HTLC`;
  const footerWatcherEl = document.getElementById('audit-footer-watcher-text');
  if (footerWatcherEl) {
    footerWatcherEl.innerHTML = `TRU SPV &amp; ${contractLabel} Watcher`;
  }

  let isSettled = Boolean(s.status === 'Claimed' || s.is_spent || s.spent_by_txid || s.base_claimed || s.vault_status === 1 || s.vault_step === 4);
  let truTx = s.txid || '';
  let baseTx = s.base_lock_tx || '';
  let hasLockedBase = typeof hasCounterchainLock === 'function'
    ? (hasCounterchainLock(s) || Boolean(isSettled))
    : Boolean(baseTx || isSettled || s.base_claimed);
  let hasSafeTru = Boolean(s.is_safe || (Number(s.confirmations) >= 6));

  // Cross-reference live automation logs strictly for this swap
  const relevantLogs = getLogsForSwap(cleanH);
  if (Array.isArray(relevantLogs) && shortH) {
    for (const l of relevantLogs) {
      if (l.includes('Atomic Swap Complete') || l.includes('Sweeping TRU funds')) {
        isSettled = true;
        hasLockedBase = true;
        hasSafeTru = true;
      }
      if (l.includes('Claiming') && l.includes('from HTLC: TXID')) {
        const m = l.match(/TXID\s+([a-fA-F0-9]{64})/);
        if (m && (!truTx || !s.txid)) truTx = m[1];
      }
      if (l.includes('USDC Locked on Base!') || l.includes('USDC Locked on Solana!')) {
        hasLockedBase = true;
        const m = l.match(/(?:TX:\s*|Sig:\s*)(0x[a-fA-F0-9]{64}|[1-9A-HJ-NP-za-km-z]{10,88})/);
        if (m && !baseTx) baseTx = m[1];
      }
      if (l.includes('Seller TRU Finalized (6/6 SAFE)!') || l.includes('Seller TRU Finalized (6/6 SAFE,')) {
        hasSafeTru = true;
      }
    }
  }

  if (isSettled) {
    hasLockedBase = true;
    hasSafeTru = true;
  }

  const confs = Number(s.confirmations) || (hasSafeTru ? 6 : 0);
  const isSafe = hasSafeTru || confs >= 6;
  const isMined = isSafe || Boolean((s.block_height && s.block_height > 0) || confs > 0);
  const isBroadcasted = isMined || Boolean(truTx);
  const hasBaseSwap = hasLockedBase;

  // Update status badge
  const badgeEl = document.getElementById('audit-stage-status-badge');
  if (badgeEl) {
    if (isSettled) {
      badgeEl.innerText = 'SETTLED';
      badgeEl.style.color = '#10b981';
    } else {
      badgeEl.innerText = 'ACTIVE';
      badgeEl.style.color = '#38bdf8';
    }
  }

  const isBuy = s.direction === 2;
  const hasSecret = Boolean(s.has_secret || (s.secret && !s.secret.startsWith('00000000') && s.secret.length === 64));
  const isBaseFirst = (isBuy === hasSecret) || (hasBaseSwap && !isSafe);
  const isMakerBuyer = isBuy && hasSecret;
  const isTakerBuyer = isBuy && !hasSecret;
  const usdcAmt = Number(s.amount_usdc || 0);
  const truAmt = Number(s.amount_tru || 0);
  const counterpartyBeneficiary = String(
    s.beneficiary ||
    (isSolana ? (s.maker_solana_address || s.taker_solana_address || s.taker_base) : (s.maker_base_address || s.taker_base)) ||
    ''
  ).trim();

  // Step Descriptions & Statuses
  let confDesc = '';
  if (isSettled) {
    confDesc = confs >= 6
      ? ` Achieved 6/6 confirmations! Trustless settlement finalized.`
      : ` Fast Settlement: Verified on-chain (${confs}/6 blocks) and settled early.`;
  } else if (confs >= 6) {
    confDesc = ` Achieved 6/6 confirmations! Verified safe on TRU chain.`;
  } else {
    confDesc = ` Current: ${confs}/6 blocks confirmed (${Math.round((Math.min(confs, 6) / 6) * 100)}%).`;
  }
  const confStatus = isSettled
    ? (confs >= 6 ? "SAFE (6/6)" : `EARLY (${confs}/6)`)
    : (confs >= 6 ? "SAFE (6/6)" : (isMined ? `CONFIRMING (${confs}/6)` : "WAITING"));
  const confClass = (isSettled || confs >= 6) ? "completed" : (isMined ? "active" : "");

  let baseLockDesc = '';
  const safeBaseTx = escapeHtml(sanitizeIdentifier(baseTx));
  if (hasBaseSwap) {
    const solCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
    if (isSolana) {
      const solHtlc = typeof getActiveHtlcAddress === 'function' ? getActiveHtlcAddress(true) : '';
      const solHtlcUrl = escapeHtml(typeof getExplorerHtlcUrl === 'function' ? getExplorerHtlcUrl(true) : `https://explorer.solana.com/${solCluster}`);
      const solTxUrl = escapeHtml(typeof getExplorerTxUrl === 'function' ? getExplorerTxUrl(true, safeBaseTx) : '');
      baseLockDesc = `Solana HTLC Program: <a href="${solHtlcUrl}" target="_blank" rel="noopener noreferrer" style="color: #60a5fa;">${solHtlc ? escapeHtml(solHtlc.slice(0, 8)) + '... ↗' : 'View Program ↗'}</a> ${baseTx ? `| Sig: <a href="${solTxUrl}" target="_blank" rel="noopener noreferrer" style="color: #60a5fa;">${safeBaseTx.slice(0, 10)}... ↗</a>` : ''}`;
    } else {
      const baseHtlcUrl = escapeHtml(typeof getExplorerHtlcUrl === 'function' ? getExplorerHtlcUrl(false) : `${BASE_EXPLORER_URL}/address/${BASE_HTLC_ADDR}`);
      const baseTxUrl = escapeHtml(typeof getExplorerTxUrl === 'function' ? getExplorerTxUrl(false, safeBaseTx) : `${BASE_EXPLORER_URL}/tx/${safeBaseTx}`);
      baseLockDesc = `BaseHTLC Contract: <a href="${baseHtlcUrl}" target="_blank" rel="noopener noreferrer" style="color: #60a5fa;">${escapeHtml(BASE_HTLC_ADDR.slice(0, 8))}... ↗</a> ${baseTx ? `| TX: <a href="${baseTxUrl}" target="_blank" rel="noopener noreferrer" style="color: #60a5fa;">${safeBaseTx.slice(0, 10)}... ↗</a>` : ''}`;
    }
  } else if (isBaseFirst) {
    if (isBuy) {
      baseLockDesc = ` Locking ${usdcAmt.toFixed(2)} USDC on ${contractLabel} (Self-Initiated Escrow)...`;
    } else {
      baseLockDesc = ` Awaiting Buyer deposit of ${usdcAmt.toFixed(2)} USDC on ${contractLabel}...`;
    }
  } else if (isTakerBuyer) {
    if (isSafe) {
      baseLockDesc = ` 6/6 Confirmed! Autonomous Buyer Safety Guard locking ${usdcAmt.toFixed(2)} USDC on ${targetNetworkName}...`;
    } else {
      baseLockDesc = ` Safety Lock: Buyer holds USDC until TRU reaches 6 confirmations (${confs}/6).`;
    }
  } else if (isSafe) {
    baseLockDesc = ` Awaiting Buyer deposit of ${usdcAmt.toFixed(2)} USDC on ${targetNetworkName} now that TRU is confirmed (6/6).`;
  } else {
    baseLockDesc = ` Safety Lock: Buyer holds USDC until TRU reaches 6 confirmations.`;
  }
  const baseLockStatus = hasBaseSwap
    ? "LOCKED"
    : (isBaseFirst ? (isBuy ? "DEPOSITING" : "AWAITING BUYER") : (isTakerBuyer ? (isSafe ? "LOCKING USDC" : "WAITING CONFS") : (isSafe ? "AWAITING BUYER" : "WAITING CONFS")));
  const baseLockClass = hasBaseSwap ? "completed" : ((isBaseFirst || (isTakerBuyer && isSafe) || (!isBuy && isSafe)) ? "active" : "");

  const safeTruTx = escapeHtml(sanitizeIdentifier(truTx));
  const safeBlockHeight = escapeHtml(String(s.block_height || 'Mempool'));
  let truLockDesc = truTx
    ? `TRU TXID: <span class="copyable-tx" style="color: #38bdf8; cursor: pointer;" onclick="openTruTxModal('${safeTruTx}', event)">${safeTruTx.slice(0, 16)}...${safeTruTx.slice(-12)} </span> (${isMined ? 'Confirmed on-chain' : 'Block #' + safeBlockHeight})`
    : (isBuy ? ` Awaiting Seller TRU lock broadcast on TRU chain...` : `Locking ${truAmt.toFixed(4)} TRU on TRU blockchain...`);
  const truLockStatus = isMined ? "MINED" : (isBroadcasted ? "IN MEMPOOL" : (isBuy ? "AWAITING SELLER" : "PENDING"));
  const truLockClass = isMined ? "completed" : (isBroadcasted ? "active" : "");

  let settleDesc = '';
  const canSweep = isSettled || (isSafe && hasBaseSwap);
  if (isSettled) {
    settleDesc = ` Secret revealed on-chain and funds swept to respective local vaults!`;
  } else if (isSafe && hasBaseSwap) {
    settleDesc = ` Preimage ready! Autonomous daemon sweeping funds...`;
  } else {
    settleDesc = ` Waiting for previous stages to finalize (TRU 6/6 confirmations).`;
  }
  const settleStatus = isSettled ? "SETTLED" : (canSweep ? "SWEEPING" : "WAITING");
  const settleClass = isSettled ? "completed" : (canSweep ? "active" : "");

  let steps = [];
  if (isBaseFirst) {
    // BUYER-INITIATED SWAP (Buyer locks Base USDC first): Base USDC Lock -> Seller TRU Lock -> Confirmations -> Settlement
    steps = [
      {
        num: 1,
        name: "Step 1: Order Matching & Preimage Hash Generation",
        desc: `HTLC Hash160: 0x${escapeHtml(cleanH)} | Direction: ${isBuy ? (hasSecret ? 'BUY TRU (Maker)' : 'BUY TRU (Taker)') : (hasSecret ? 'SELL TRU (Maker)' : 'SELL TRU (Taker)')}`,
        status: "COMPLETED",
        cssClass: "completed"
      },
      {
        num: 2,
        name: `Step 2: ${targetNetworkName} USDC Smart Contract Lock`,
        desc: baseLockDesc,
        status: baseLockStatus,
        cssClass: baseLockClass
      },
      {
        num: 3,
        name: "Step 3: TRU Blockchain HTLC Script Broadcast",
        desc: truLockDesc,
        status: truLockStatus,
        cssClass: truLockClass
      },
      {
        num: 4,
        name: "Step 4: ConfirmationGuard Autonomous Verification",
        desc: confDesc,
        status: confStatus,
        cssClass: confClass
      },
      {
        num: 5,
        name: "Step 5: Preimage Secret Reveal & Trustless Settlement",
        desc: settleDesc,
        status: settleStatus,
        cssClass: settleClass
      }
    ];
  } else {
    // SELLER-INITIATED SWAP (Seller locks TRU first): Seller TRU Lock -> Confirmations -> Base USDC Lock -> Settlement
    steps = [
      {
        num: 1,
        name: "Step 1: Order Matching & Preimage Hash Generation",
        desc: `HTLC Hash160: 0x${escapeHtml(cleanH)} | Direction: ${isBuy ? (hasSecret ? 'BUY TRU (Maker)' : 'BUY TRU (Taker)') : (hasSecret ? 'SELL TRU (Maker)' : 'SELL TRU (Taker)')}`,
        status: "COMPLETED",
        cssClass: "completed"
      },
      {
        num: 2,
        name: "Step 2: TRU Blockchain HTLC Script Broadcast",
        desc: truLockDesc,
        status: truLockStatus,
        cssClass: truLockClass
      },
      {
        num: 3,
        name: "Step 3: ConfirmationGuard Autonomous Verification",
        desc: confDesc,
        status: confStatus,
        cssClass: confClass
      },
      {
        num: 4,
        name: `Step 4: ${targetNetworkName} USDC Smart Contract Lock`,
        desc: baseLockDesc,
        status: baseLockStatus,
        cssClass: baseLockClass
      },
      {
        num: 5,
        name: "Step 5: Preimage Secret Reveal & Trustless Settlement",
        desc: settleDesc,
        status: settleStatus,
        cssClass: settleClass
      }
    ];
  }

  stepsContainer.innerHTML = steps.map(st => `
    <div class="audit-step-row ${st.cssClass}">
      <span class="audit-step-badge">${st.status}</span>
      <div class="audit-step-content">
        <div class="audit-step-name">${st.name}</div>
        <div class="audit-step-desc">${st.desc}</div>
      </div>
    </div>
  `).join('');

  // Update LED bar indicators (matching telemetry spectrum: green, yellow, orange, red, cyan)
  const ledPills = document.querySelectorAll('#automation-audit-modal .audit-modal-led-bar .led-pill');
  if (ledPills && ledPills.length === 5) {
    const colors = ['green', 'yellow', 'orange', 'red', 'cyan'];
    steps.forEach((st, idx) => {
      const isDone = st.cssClass === 'completed';
      const isActive = st.cssClass === 'active';
      const c = colors[idx] || 'cyan';
      ledPills[idx].className = `led-pill led-pill-${idx + 1} ` + (isDone ? `active-${c}` : (isActive ? `active-${c} pulse` : 'dim'));
    });
  }
}

