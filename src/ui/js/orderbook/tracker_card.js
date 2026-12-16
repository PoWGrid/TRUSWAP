function renderTrackerCard(s) {
    const isBuy = s.direction === 2;
    const sideClass = isBuy ? 'side-buy' : 'side-sell';
    const sideText = isBuy ? '<span style="color: #10b981; font-weight: 700;">BUY TRU</span>' : '<span style="color: #ef4444; font-weight: 700;">SELL TRU</span>';
    const truAmt = Number(s.amount_tru) || 0;
    const knownUsdc = typeof hasKnownSwapUsdc === 'function' ? hasKnownSwapUsdc(s) : Boolean(Number(s.amount_usdc) > 0);
    const usdcAmt = knownUsdc ? Number(s.amount_usdc) : truAmt;
    const usdcDisplay = knownUsdc ? usdcAmt.toFixed(2) : '—';
    const rate = (knownUsdc && truAmt > 0) ? (usdcAmt / truAmt).toFixed(4) : '—';
    const confs = Number(s.confirmations) || 0;
    const isSafe = s.is_safe || confs >= 6;
    const percent = Math.min(100, Math.round((Math.min(confs, 6) / 6) * 100));
    const cleanHash = sanitizeHex((s.hash160_hex || '').replace(/^0x/, '').toLowerCase());
    const shortHash = cleanHash.length >= 10 ? `${cleanHash.slice(0, 4)}...${cleanHash.slice(-4)}` : cleanHash;
    const chainInfo = typeof getSwapChainInfo === 'function'
      ? getSwapChainInfo(s)
      : { isSolana: false, chainLabel: 'Base', networkLabel: 'Base' };
    const isSolana = chainInfo.isSolana;
    const isUndeterminedRecovery = Boolean(s.orphaned_recovery && !s.base_swap_id && !s.solana_swap_id && !s.taker_base);
    const chainLabel = isUndeterminedRecovery ? 'Base/Sol' : chainInfo.chainLabel;
    const hasBaseSwap = typeof hasCounterchainLock === 'function'
      ? hasCounterchainLock(s)
      : Boolean(s.base_lock_tx || s.base_claimed || s.status === 'Claimed' || s.vault_status === 1);

    const timeDisplay = s.hours_remaining !== undefined && Number(s.hours_remaining) > 0
      ? `~${Number(s.hours_remaining).toFixed(1)}h left`
      : 'Active';

    const baseLockTx = String(s.base_lock_tx || '');
    const truLockTx = String(s.txid || '');
    const safeTruLockTx = escapeHtml(sanitizeIdentifier(truLockTx));

    const isTruMined = Boolean((s.block_height && s.block_height > 0) || confs > 0);
    const isTruBroadcasted = Boolean(truLockTx);

    const isSettled = Boolean(s.status === 'Claimed' || s.is_spent || s.base_claimed);
    const barClass = (isSafe || isSettled) ? 'bar-safe' : 'bar-confirming';
    const barWidth = isSettled ? 100 : Math.max(8, percent);

    const statusHeadline = isSettled
      ? `Swap Settled`
      : (isSafe
        ? `TRU Confirmed: 6/6`
        : (isTruMined
          ? `TRU: ${confs}/6 Confs`
          : (isTruBroadcasted
            ? `TRU in Mempool`
            : `Waiting Lock...`)));

    const statusSubtext = isSettled
      ? `Claimed`
      : (isSafe
        ? `Settling...`
        : (isTruMined
          ? `${Math.max(0, 6 - confs)} left`
          : (isTruBroadcasted
            ? `Mining (0/6)`
            : `Pending`)));

    const step1Done = Boolean(hasBaseSwap || baseLockTx || s.base_claimed || s.status === 'Claimed');
    const step2Done = isTruMined;

    const waitTooltip = escapeHtml(String(s.wait_reason || 'Autonomous settlement engine'));
    let actionBtnHtml = '';
    if (isSettled) {
      actionBtnHtml = `<span class="ob-status-capsule status-claimed" style="padding: 2px 6px; font-weight: 700; font-size: 0.69rem;">✓ SETTLED</span>`;
    } else if (s.status === 'Expired' || (Number(s.timelock) > 0 && Number(s.hours_remaining) <= 0)) {
      actionBtnHtml = `<span style="color: #f87171; font-weight: 700; font-size: 0.70rem; font-family: var(--font-mono); white-space: nowrap;" title="${waitTooltip}">Auto-refunding</span>`;
    } else if (isSafe && hasBaseSwap) {
      actionBtnHtml = `<span style="color: #38bdf8; font-weight: 700; font-size: 0.70rem; font-family: var(--font-mono); display: inline-flex; align-items: center; gap: 4px; white-space: nowrap;" title="${waitTooltip}"><span class="tracker-automation-pulse"></span> Settling</span>`;
    } else if (isSafe && !hasBaseSwap) {
      actionBtnHtml = `<span style="color: #60a5fa; font-weight: 600; font-size: 0.70rem; font-family: var(--font-mono); white-space: nowrap;" title="${waitTooltip}"> ${isBuy && s.is_mine ? 'Auto-locking' : 'Wait USDC'}</span>`;
    } else if (confs > 0) {
      actionBtnHtml = `<span style="color: #fbbf24; font-weight: 700; font-size: 0.70rem; font-family: var(--font-mono); white-space: nowrap;" title="${waitTooltip}"> ${confs}/6 Confs</span>`;
    } else if (isTruBroadcasted) {
      actionBtnHtml = `<span style="color: #fbbf24; font-weight: 700; font-size: 0.70rem; font-family: var(--font-mono); display: inline-flex; align-items: center; gap: 4px; white-space: nowrap;" title="${waitTooltip}"> Mining...</span>`;
    } else {
      actionBtnHtml = `<span style="color: #94a3b8; font-weight: 600; font-size: 0.70rem; font-family: var(--font-mono); white-space: nowrap;" title="${waitTooltip}"> Active</span>`;
    }

    const shortBaseTx = baseLockTx ? (baseLockTx.startsWith('0x') ? `0x${baseLockTx.slice(2, 6)}...${baseLockTx.slice(-4)}` : `${baseLockTx.slice(0, 4)}...${baseLockTx.slice(-4)}`) : '';
    const shortTruTx = truLockTx ? `${truLockTx.slice(0, 4)}...${truLockTx.slice(-4)}` : '';

    const safeBaseLockTx = sanitizeJsArg(baseLockTx);
    const safeBaseLockTxHtml = escapeHtml(safeBaseLockTx);
    const safeShortBaseTx = escapeHtml(shortBaseTx);
    const safeShortTruTx = escapeHtml(shortTruTx);
    const solCluster = (typeof IS_TESTNET !== 'undefined' && IS_TESTNET) ? '?cluster=devnet' : '';
    const targetExplorerTxUrl = escapeHtml(typeof getExplorerTxUrl === 'function'
      ? getExplorerTxUrl(isSolana, safeBaseLockTx)
      : (isSolana ? `https://explorer.solana.com/tx/${safeBaseLockTx}${solCluster}` : `${BASE_EXPLORER_URL}/tx/${safeBaseLockTx}`));
    const targetExplorerTitle = isSolana
      ? `View Solana Lock TX on Solana Explorer`
      : `View Base Lock TX on Basescan`;

    const step1TxHtml = baseLockTx
      ? `<a href="${targetExplorerTxUrl}" target="_blank" rel="noopener noreferrer" class="tracker-step-tx tracker-link-base" title="${targetExplorerTitle}" onclick="event.stopPropagation()">TX: ${safeShortBaseTx} ↗</a>`
      : '';

    const step2TxHtml = truLockTx
      ? `<span class="tracker-step-tx tracker-link-tru copyable-tx" style="cursor: pointer;" data-open-tru-tx="${safeTruLockTx}" title="View TRU Lock in Built-in Explorer: ${safeTruLockTx}">TX: ${safeShortTruTx} </span>`
      : '';

    const hasSecret = Boolean(s.has_secret || (s.secret && !s.secret.startsWith('00000000') && s.secret.length === 64));
    const isBaseFirst = (isBuy === hasSecret) || (hasBaseSwap && !isSafe);

    const confBadge = isSafe
      ? `<span class="tracker-step-tx tracker-badge-safe"> Safe (≥6)</span>`
      : (confs > 0 ? `<span class="tracker-step-tx tracker-badge-mining"> ${confs}/6 Confs</span>` : `<span class="tracker-step-tx tracker-badge-pending"> 0/6 Confs</span>`);

    let pipelineHtml = '';
    if (isBaseFirst) {
      // BUYER-INITIATED SWAP: 1. USDC -> 2. TRU Lock -> 3. Confirmations -> 4. Settlement
      const p1Done = step1Done;
      const p1Class = isSettled || p1Done ? 'step-completed' : 'step-active';
      const p1Status = (isSettled || p1Done) ? ' Locked' : ' Deposit...';
      const p1Badge = step1TxHtml || (p1Done ? `<span class="tracker-step-tx tracker-badge-safe"> Locked</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Pending</span>`);

      const p2Done = step2Done;
      const p2Class = isSettled || p2Done ? 'step-completed' : (isTruBroadcasted ? 'step-active' : 'step-pending');
      const p2Status = (isSettled || p2Done) ? (s.block_height ? ` #${s.block_height}` : ' Mined') : (isTruBroadcasted ? ' In Mempool' : ' Wait TRU');
      const p2Badge = step2TxHtml || (p2Done ? `<span class="tracker-step-tx tracker-badge-safe"> Mined</span>` : (isTruBroadcasted ? `<span class="tracker-step-tx tracker-badge-mining"> Mempool</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Pending</span>`));

      const p3Done = isSettled || isSafe;
      const p3Class = isSettled || p3Done ? 'step-completed' : (p2Done ? 'step-active' : 'step-pending');
      const p3Status = isSettled ? (confs >= 6 ? ' 6/6 Confirmed' : ` ${confs}/6 (OVERRIDE)`) : (isSafe ? ` 6/6 Confirmed` : (p2Done ? ` ${confs}/6 blocks` : ' Waiting'));
      const p3Badge = confBadge;

      const p4Done = isSettled;
      const p4Class = p4Done ? 'step-completed' : (p3Done ? 'step-active' : 'step-pending');
      const p4Status = p4Done ? ' Claimed' : (isSafe ? ' Ready' : ' Waiting');
      const p4Badge = p4Done
        ? `<span class="tracker-step-tx tracker-badge-safe"> Settled</span>`
        : (isSafe ? `<span class="tracker-step-tx tracker-badge-ready"> Ready</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Pending</span>`);

      pipelineHtml = `
        <div class="tracker-pipeline">
          <div class="tracker-pipe-step ${p1Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">1. ${chainLabel} USDC</span>
              <span class="tracker-step-status">${p1Status}</span>
            </div>
            ${p1Badge}
          </div>
          <div class="tracker-pipe-step ${p2Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">2. TRU Lock</span>
              <span class="tracker-step-status">${p2Status}</span>
            </div>
            ${p2Badge}
          </div>
          <div class="tracker-pipe-step ${p3Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">3. Confirmations</span>
              <span class="tracker-step-status">${p3Status}</span>
            </div>
            ${p3Badge}
          </div>
          <div class="tracker-pipe-step ${p4Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">4. Settlement</span>
              <span class="tracker-step-status">${p4Status}</span>
            </div>
            ${p4Badge}
          </div>
        </div>
      `;
    } else {
      // SELL TRU: 1. TRU Lock -> 2. Confirmations -> 3. USDC -> 4. Settlement
      const p1Done = step2Done;
      const p1Class = isSettled || p1Done ? 'step-completed' : (isTruBroadcasted ? 'step-active' : 'step-pending');
      const p1Status = (isSettled || p1Done) ? (s.block_height ? ` #${s.block_height}` : ' Mined') : (isTruBroadcasted ? ' In Mempool' : ' Pending');
      const p1Badge = step2TxHtml || (p1Done ? `<span class="tracker-step-tx tracker-badge-safe"> Mined</span>` : (isTruBroadcasted ? `<span class="tracker-step-tx tracker-badge-mining"> Mempool</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Pending</span>`));

      const p2Done = isSettled || isSafe;
      const p2Class = isSettled || p2Done ? 'step-completed' : (p1Done ? 'step-active' : 'step-pending');
      const p2Status = isSettled ? (confs >= 6 ? ' 6/6 Confirmed' : ` ${confs}/6 (OVERRIDE)`) : (isSafe ? ` 6/6 Confirmed` : (p1Done ? ` ${confs}/6 blocks` : ' Waiting'));
      const p2Badge = confBadge;

      const p3Done = hasBaseSwap;
      const p3Class = isSettled || p3Done ? 'step-completed' : (p2Done ? 'step-active' : 'step-pending');
      const p3Status = (isSettled || p3Done) ? ' Locked' : (p2Done ? ' Wait USDC' : ' Wait Confs');
      const p3Badge = step1TxHtml || (p3Done ? `<span class="tracker-step-tx tracker-badge-safe"> Locked</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Waiting</span>`);

      const p4Done = isSettled;
      const p4Class = p4Done ? 'step-completed' : (p3Done ? 'step-active' : 'step-pending');
      const p4Status = p4Done ? ' Claimed' : (p3Done ? ' Ready' : ' Waiting');
      const p4Badge = p4Done
        ? `<span class="tracker-step-tx tracker-badge-safe"> Settled</span>`
        : (isSafe ? `<span class="tracker-step-tx tracker-badge-ready"> Ready</span>` : `<span class="tracker-step-tx tracker-badge-pending"> Pending</span>`);

      pipelineHtml = `
        <div class="tracker-pipeline">
          <div class="tracker-pipe-step ${p1Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">1. TRU Lock</span>
              <span class="tracker-step-status">${p1Status}</span>
            </div>
            ${p1Badge}
          </div>
          <div class="tracker-pipe-step ${p2Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">2. Confirmations</span>
              <span class="tracker-step-status">${p2Status}</span>
            </div>
            ${p2Badge}
          </div>
          <div class="tracker-pipe-step ${p3Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">3. ${chainLabel} USDC</span>
              <span class="tracker-step-status">${p3Status}</span>
            </div>
            ${p3Badge}
          </div>
          <div class="tracker-pipe-step ${p4Class}">
            <div class="tracker-step-meta-top">
              <span class="tracker-step-title">4. Settlement</span>
              <span class="tracker-step-status">${p4Status}</span>
            </div>
            ${p4Badge}
          </div>
        </div>
      `;
    }

    const targetSwapId = String((isSolana ? s.solana_swap_id : s.base_swap_id) || s.solana_swap_id || s.base_swap_id || '').trim();
    const htlcUrl = escapeHtml(typeof getExplorerHtlcUrl === 'function'
      ? getExplorerHtlcUrl(isSolana)
      : (isSolana ? `https://explorer.solana.com/${solCluster}` : `${BASE_EXPLORER_URL}/address/${BASE_HTLC_ADDR}`));
    const baseFooterLink = baseLockTx
      ? `<a href="${targetExplorerTxUrl}" target="_blank" rel="noopener noreferrer" class="tracker-link tracker-link-base" title="${chainLabel} USDC Lock TX: ${safeBaseLockTxHtml}">${chainLabel} Lock: ${safeShortBaseTx} ↗</a>`
      : (targetSwapId ? `<a href="${htlcUrl}" target="_blank" rel="noopener noreferrer" class="tracker-link" title="${chainLabel} HTLC Contract">${chainLabel} HTLC ↗</a>` : '');

    const truFooterLink = truLockTx
      ? `<span class="tracker-link tracker-link-tru copyable-tx" style="cursor: pointer;" data-open-tru-tx="${safeTruLockTx}" title="View TRU Lock in Built-in Explorer: ${safeTruLockTx}">TRU Lock: ${safeShortTruTx} </span>`
      : '';

    return `
      <div class="in-progress-deal-card" id="deal-${escapeHtml(cleanHash)}">
        <div class="tracker-deal-top">
          <div class="tracker-deal-header-row">
            <span class="tracker-deal-badge-side ${sideClass}">${sideText}</span>
            <div class="tracker-deal-timer">${escapeHtml(timeDisplay)}</div>
          </div>
          <div class="tracker-deal-amounts-row">
            <div class="tracker-deal-amounts">
              <span class="tracker-amt-item">${truAmt.toFixed(4)} <span class="tracker-token">TRU</span></span>
              <span class="tracker-amt-sep">↔</span>
              <span class="tracker-amt-item">${usdcDisplay} <span class="tracker-token">USDC</span></span>
              <span class="tracker-deal-rate">(@ ${escapeHtml(rate)})</span>
            </div>
          </div>
        </div>

        <div class="tracker-progress-card">
          <div class="tracker-progress-labels">
            <span class="tracker-progress-headline">${escapeHtml(statusHeadline)}</span>
            <span class="tracker-progress-subtext">${escapeHtml(statusSubtext)}</span>
          </div>
          <div class="tracker-progress-track" title="Confirmations: ${escapeHtml(String(confs))} of 6">
            <div class="tracker-progress-fill ${barClass}" style="width: ${barWidth}%;"></div>
          </div>
        </div>

        ${pipelineHtml}

        <div class="tracker-automation-bar">
          <div class="tracker-automation-info">
            <span class="tracker-automation-pulse"></span>
            <span class="tracker-automation-tag">AUTO:</span>
            <span class="tracker-automation-preview" id="deal-log-preview-${escapeHtml(cleanHash)}">${escapeHtml(getLatestAutomationLogForSwap(s))}</span>
          </div>
          <button type="button" class="btn-open-audit-modal" data-audit-hash="${escapeHtml(cleanHash)}" title="Open full real-time automation process and audit log">
             Audit
          </button>
        </div>

        <div class="tracker-deal-footer">
          <div class="tracker-footer-meta" title="Swap Secret Hash: ${escapeHtml(cleanHash)}">
            <span class="tracker-hash-label">Hash:</span>
            <span class="tracker-hash-val">${escapeHtml(shortHash)}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 6px; font-size: 0.65rem;" data-copy-tx="${escapeHtml(cleanHash)}" title="Copy Secret Hash"><svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="display:inline-block; vertical-align:middle; margin-right:2px;"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>Copy</button>
          </div>
          <div class="tracker-footer-action">
            ${actionBtnHtml}
          </div>
        </div>
      </div>
    `;
}

if (!window.__trackerAuditClickDelegated) {
  window.__trackerAuditClickDelegated = true;
  document.addEventListener('click', (e) => {
    const btn = e.target && typeof e.target.closest === 'function' ? e.target.closest('[data-audit-hash]') : null;
    if (btn && typeof openAutomationAuditModal === 'function') {
      openAutomationAuditModal(btn.dataset.auditHash);
    }
  });
}
