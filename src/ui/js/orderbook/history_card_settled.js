function renderSettledCard(s) {
    const isBuy = s.direction === 2;
    const sideClass = isBuy ? 'side-buy' : 'side-sell';
    const sideText = isBuy ? '<span style="color: #10b981; font-weight: 700;">BUY TRU</span>' : '<span style="color: #ef4444; font-weight: 700;">SELL TRU</span>';
    const timeDisplay = s.timelock
      ? new Date(s.timelock * 1000).toLocaleString([], { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })
      : (s.block_height ? `Block #${s.block_height}` : '—');
    const truAmt = Number(s.amount_tru) || 0;
    const knownUsdc = typeof hasKnownSwapUsdc === 'function' ? hasKnownSwapUsdc(s) : Boolean(Number(s.amount_usdc) > 0);
    const usdcAmt = knownUsdc ? Number(s.amount_usdc) : 0;
    const usdcDisplay = knownUsdc ? usdcAmt.toFixed(2) : '—';
    const priceDisplay = (knownUsdc && truAmt > 0) ? `$${(usdcAmt / truAmt).toFixed(4)} / TRU` : '—';
    const shortClaimTx = s.spent_by_txid ? `${s.spent_by_txid.slice(0, 6)}...${s.spent_by_txid.slice(-4)}` : 'On-Chain';
    const isRefunded = s.status === 'Refunded' || s.vault_status === 2;
    const isExpired = s.status === 'Expired';
    const isAborted = s.status === 'Aborted' || s.vault_status === 3;

    const cleanHash = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
    const shortHash = cleanHash.length >= 10 ? `${cleanHash.slice(0, 4)}...${cleanHash.slice(-4)}` : cleanHash;

    let targetSwapId = (s.base_swap_id || s.solana_swap_id || '').trim();
    if (targetSwapId.includes(':') || targetSwapId.length < 64) {
      targetSwapId = '';
    }
    const cleanTargetId = targetSwapId ? targetSwapId.toLowerCase().replace(/^0x/, '') : '';

    const isSolana = Boolean(
      s.chain === 'solana' ||
      (s.source_chain && s.source_chain.toLowerCase().includes('solana')) ||
      (s.taker_base && !s.taker_base.startsWith('0x') && s.taker_base.length > 25) ||
      (s.beneficiary && !s.beneficiary.startsWith('0x') && s.beneficiary.length > 25) ||
      (s.maker_solana_address && s.maker_solana_address.length > 25) ||
      (s.taker_solana_address && s.taker_solana_address.length > 25)
    );
    const netLabel = isSolana ? 'Solana' : BASE_NETWORK_NAME;

    const isBaseClaimed = Boolean(
      s.base_claimed ||
      (typeof claimedBaseSwaps !== 'undefined' && (
        claimedBaseSwaps.has(cleanHash) ||
        (cleanTargetId && (claimedBaseSwaps.has(cleanTargetId) || claimedBaseSwaps.has('0x' + cleanTargetId)))
      ))
    );

    let statusBadgeHtml = '';
    let cardModifierClass = '';
    if (isRefunded) {
      statusBadgeHtml = `<span class="hist-badge-status status-refunded">REFUNDED</span>`;
      cardModifierClass = 'card-refunded';
    } else if (isExpired) {
      statusBadgeHtml = `<span class="hist-badge-status status-refunded">EXPIRED</span>`;
      cardModifierClass = 'card-refunded';
    } else if (isAborted) {
      statusBadgeHtml = `<span class="hist-badge-status status-refunded">ABORTED</span>`;
      cardModifierClass = 'card-refunded';
    } else if (isBaseClaimed) {
      statusBadgeHtml = `<span class="hist-badge-status status-claimed">✓ ${isSolana ? 'SOLANA' : 'BASE'} CLAIMED</span>`;
      cardModifierClass = 'card-claimed';
    } else {
      statusBadgeHtml = `<span class="hist-badge-status status-claimed">✓ TRU CLAIMED</span>`;
      cardModifierClass = 'card-claimed';
    }

    let actionBtnHtml = '';
    const isVaultSettled = s.vault_status === 1 && Number(s.vault_step) >= 4;
    if (!isBuy && !isRefunded && !isExpired && !isAborted && !isBaseClaimed && !isVaultSettled && cleanTargetId && cleanTargetId.length >= 64) {
      const fullSwapId = isSolana ? sanitizeJsArg(cleanTargetId) : ('0x' + sanitizeHex(cleanTargetId));
      const fallback = knownUsdc
        ? `Auto-claiming ${usdcAmt.toFixed(2)} USDC on ${netLabel}...`
        : `Auto-claiming USDC on ${netLabel}...`;
      const waitText = escapeHtml(String(s.wait_reason || fallback));
      actionBtnHtml = `<div class="hist-status-note note-info" title="${waitText}">${escapeHtml(fallback)}</div>`;
      if (!isSolana && typeof checkBaseSwapClaimed === 'function') {
        checkBaseSwapClaimed(fullSwapId, cleanHash);
      }
    }

    const baseLockTx = s.base_lock_tx || '';
    const truLockTx = s.txid || '';
    const safeTruLockTx = escapeHtml(sanitizeIdentifier(truLockTx));
    const safeSpentByTxid = escapeHtml(sanitizeIdentifier(s.spent_by_txid || ''));
    const shortBaseTx = baseLockTx ? (baseLockTx.startsWith('0x') ? `0x${baseLockTx.slice(2, 6)}...${baseLockTx.slice(-4)}` : `${baseLockTx.slice(0, 4)}...${baseLockTx.slice(-4)}`) : '';
    const shortTruTx = truLockTx ? `${truLockTx.slice(0, 6)}...${truLockTx.slice(-4)}` : '';

    return `
      <div class="history-deal-card ${cardModifierClass}">
        <!-- 1. Header -->
        <div class="hist-card-header">
          <div class="hist-card-badges">
            <span class="hist-badge-side ${sideClass}">${sideText}</span>
            ${statusBadgeHtml}
          </div>
          <div class="hist-card-meta">
            <span class="hist-block-pill" onclick="if(typeof openBlockModal==='function')openBlockModal(${Number(s.block_height) || 0}, event)" title="View Block #${Number(s.block_height) || 0}">#${Number(s.block_height) || 0}</span>
            <span class="hist-time-pill">${timeDisplay}</span>
          </div>
        </div>

        <!-- 2. Amounts Box -->
        <div class="hist-card-amounts-box">
          <div class="hist-amounts-grid">
            <div class="hist-amt-col">
              <span class="hist-amt-label">TRU Amount</span>
              <span class="hist-amt-value hist-tru-val">${truAmt.toFixed(4)} <span class="hist-unit">TRU</span></span>
            </div>
            <div class="hist-swap-arrow"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 10h14l-4-4"></path><path d="M17 14H3l4 4"></path></svg></div>
            <div class="hist-amt-col">
              <span class="hist-amt-label">USDC Total</span>
              <span class="hist-amt-value hist-usdc-val">${usdcDisplay} <span class="hist-unit">USDC</span></span>
            </div>
          </div>
          <div class="hist-rate-row">
            <span class="hist-rate-label">Effective Rate:</span>
            <span class="hist-rate-val">${priceDisplay}</span>
          </div>
        </div>

        <!-- 3. Vertical Records & TX Proofs -->
        <div class="hist-card-details">
          ${truLockTx ? `
            <div class="hist-detail-row">
              <span class="hist-detail-label">TRU Lock:</span>
              <div class="hist-detail-val">
                <span class="hist-badge hist-badge-tru copyable-tx" onclick="openTruTxModal('${safeTruLockTx}', event)" title="View in TRU Explorer">
                  <span class="hist-tx-mono">${escapeHtml(shortTruTx)}</span>
                </span>
              </div>
            </div>
          ` : ''}

          ${baseLockTx ? `
            <div class="hist-detail-row">
              <span class="hist-detail-label">${isSolana ? 'Solana' : 'Base'} Lock:</span>
              <div class="hist-detail-val">
                <a href="${escapeHtml(typeof getExplorerTxUrl === 'function' ? getExplorerTxUrl(isSolana, sanitizeJsArg(baseLockTx)) : `${BASE_EXPLORER_URL}/tx/${sanitizeJsArg(baseLockTx)}`)}" target="_blank" rel="noopener noreferrer" class="hist-badge hist-badge-base" onclick="event.stopPropagation()" title="View on ${isSolana ? 'Solana Explorer' : 'Basescan'}">
                  <span class="hist-tx-mono">${escapeHtml(shortBaseTx)}</span> ↗
                </a>
              </div>
            </div>
          ` : ''}

          <div class="hist-detail-row">
            <span class="hist-detail-label">Settlement:</span>
            <div class="hist-detail-val">
              ${s.spent_by_txid ? `
                <span class="hist-badge hist-badge-claim copyable-tx" onclick="openTruTxModal('${safeSpentByTxid}', event)" title="View Claim Tx in TRU Explorer">
                  <span class="hist-tx-mono">${escapeHtml(shortClaimTx)}</span>
                </span>
              ` : (isBaseClaimed ? `
                <a href="${escapeHtml(typeof getExplorerHtlcUrl === 'function' ? getExplorerHtlcUrl(isSolana) : `${BASE_EXPLORER_URL}/address/${BASE_HTLC_ADDR}`)}" target="_blank" rel="noopener noreferrer" class="hist-badge hist-badge-claim" onclick="event.stopPropagation()" title="USDC Claimed on ${isSolana ? 'Solana' : 'Base'}">
                  <span class="hist-tx-mono">${isSolana ? 'Solana' : 'Base'} HTLC</span> ↗
                </a>
              ` : `
                <span class="hist-status-note note-info">On-Chain</span>
              `)}
            </div>
          </div>

          ${cleanHash ? `
            <div class="hist-detail-row">
              <span class="hist-detail-label">Swap Hash:</span>
              <div class="hist-detail-val">
                <span class="hist-badge hist-badge-hash copyable-tx" onclick="copyToClipboard('${sanitizeHex(cleanHash)}', '✓ Swap Hash copied!')" title="Click to copy full secret hash">
                  <span class="hist-tx-mono">${escapeHtml(shortHash)}</span>
                </span>
              </div>
            </div>
          ` : ''}
        </div>

        <!-- 4. Actions -->
        ${actionBtnHtml ? `
          <div class="hist-card-actions">
            ${actionBtnHtml}
          </div>
        ` : ''}
      </div>
    `;
}
