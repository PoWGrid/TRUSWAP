function renderActiveCard(s) {
    const isBuy = s.direction === 2;
    const sideClass = isBuy ? 'side-buy' : 'side-sell';
    const sideText = isBuy ? '<span style="color: #10b981; font-weight: 700;">BUY TRU</span>' : '<span style="color: #ef4444; font-weight: 700;">SELL TRU</span>';
    const timeDisplay = s.hours_remaining !== undefined
      ? `~${s.hours_remaining.toFixed(1)}h left`
      : 'Active';
    const truAmt = Number(s.amount_tru) || 0;
    const knownUsdc = typeof hasKnownSwapUsdc === 'function' ? hasKnownSwapUsdc(s) : Boolean(Number(s.amount_usdc) > 0);
    const usdcAmt = knownUsdc ? Number(s.amount_usdc) : truAmt;
    const usdcDisplay = knownUsdc ? usdcAmt.toFixed(2) : '—';
    const rateDisplay = (knownUsdc && truAmt > 0) ? `$${(usdcAmt / truAmt).toFixed(4)} / TRU` : '—';
    const cleanHash = (s.hash160_hex || '').replace(/^0x/, '').toLowerCase();
    const shortHash = cleanHash.length >= 10 ? `${cleanHash.slice(0, 4)}...${cleanHash.slice(-4)}` : cleanHash;
    const confs = Number(s.confirmations) || 0;
    const isSafe = s.is_safe || confs >= 6;
    const chainInfo = typeof getSwapChainInfo === 'function'
      ? getSwapChainInfo(s)
      : { isSolana: false, networkLabel: BASE_NETWORK_NAME };
    const isSolana = chainInfo.isSolana;
    const networkLabel = chainInfo.networkLabel;

    let actionHtml = '';
    const hasBaseSwap = typeof hasCounterchainLock === 'function'
      ? hasCounterchainLock(s)
      : Boolean(s.base_lock_tx || s.base_claimed);
    const waitReason = String(s.wait_reason || '').trim();
    const renderNote = (fallback, tone) =>
      typeof renderAutoStatusNoteHtml === 'function'
        ? renderAutoStatusNoteHtml(waitReason, fallback, tone)
        : `<div class="hist-status-note ${tone}" title="${escapeHtml(waitReason || fallback)}">${escapeHtml(waitReason || fallback)}</div>`;

    if (s.status === 'Expired' || (Number(s.timelock) > 0 && Number(s.hours_remaining) <= 0)) {
      actionHtml = renderNote('Timelock expired — autonomous refund pending', 'note-warning');
    } else if (isBuy) {
      // BUY TRU ORDER (Maker is buying TRU with USDC)
      if (s.is_mine || myCreatedOrders.has(cleanHash)) {
        if (!hasBaseSwap) {
          if (isSafe || confs >= 6) {
            actionHtml = renderNote(`Seller TRU finalized (${confs}/6) — auto-locking ${usdcAmt.toFixed(2)} USDC on ${networkLabel}...`, 'note-info');
          } else {
            actionHtml = renderNote(`Awaiting 6 TRU Confs (${confs}/6) before auto-lock...`, 'note-warning');
          }
        } else if (isSafe || confs >= 6) {
          actionHtml = renderNote(`${networkLabel} USDC locked — auto-claiming ${truAmt.toFixed(4)} TRU...`, 'note-info');
        } else {
          actionHtml = renderNote(`Awaiting ${Math.max(1, 6 - confs)} blk (${confs}/6) before auto-claim...`, 'note-warning');
        }
      } else {
        // Taker
        const hasRealSecret = Boolean(s.has_secret);
        if (!hasBaseSwap) {
          actionHtml = renderNote(`TRU locked — awaiting Buyer ${networkLabel} USDC escrow...`, 'note-warning');
        } else if (hasRealSecret) {
          actionHtml = renderNote(`${networkLabel} USDC verified — auto-claiming ${usdcAmt.toFixed(2)} USDC...`, 'note-info');
        } else {
          actionHtml = renderNote('Waiting for Buyer to claim TRU on-chain...', 'note-warning');
        }
      }
    } else {
      // SELL TRU ORDER
      if (s.is_mine || myCreatedOrders.has(cleanHash)) {
        if (!isSafe) {
          actionHtml = renderNote(`Awaiting 6 TRU Confs (${confs}/6) before counterparty ${networkLabel} lock`, 'note-warning');
        } else if (hasBaseSwap) {
          actionHtml = renderNote(`${networkLabel} USDC locked — auto-claiming ${usdcAmt.toFixed(2)} USDC...`, 'note-info');
        } else {
          actionHtml = renderNote(`TRU finalized (6/6) — awaiting counterparty ${networkLabel} USDC escrow`, 'note-info');
        }
      } else {
        const htlcUrl = typeof getExplorerHtlcUrl === 'function' ? getExplorerHtlcUrl(isSolana) : `${BASE_EXPLORER_URL}/address/${BASE_HTLC_ADDR}`;
        actionHtml = `<a href="${escapeHtml(htlcUrl)}" target="_blank" rel="noopener noreferrer" class="hist-badge hist-badge-base" style="font-weight: 600;" title="HTLC Locked on-chain">HTLC Locked ↗</a>`;
      }
    }

    const baseLockTx = s.base_lock_tx || '';
    const truLockTx = s.txid || '';
    const safeTruLockTx = escapeHtml(sanitizeIdentifier(truLockTx));
    const shortBaseTx = baseLockTx ? (baseLockTx.startsWith('0x') ? `0x${baseLockTx.slice(2, 6)}...${baseLockTx.slice(-4)}` : `${baseLockTx.slice(0, 4)}...${baseLockTx.slice(-4)}`) : '';
    const shortTruTx = truLockTx ? `${truLockTx.slice(0, 6)}...${truLockTx.slice(-4)}` : '';

    return `
      <div class="history-deal-card card-active">
        <!-- 1. Header -->
        <div class="hist-card-header">
          <div class="hist-card-badges">
            <span class="hist-badge-side ${sideClass}">${sideText}</span>
            <span class="hist-badge-status status-active">ACTIVE LOCK</span>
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
            <span class="hist-rate-label">Rate:</span>
            <span class="hist-rate-val">${rateDisplay}</span>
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
                <a href="${escapeHtml(typeof getExplorerTxUrl === 'function' ? getExplorerTxUrl(isSolana, sanitizeJsArg(baseLockTx)) : `${BASE_EXPLORER_URL}/tx/${sanitizeJsArg(baseLockTx)}`)}" target="_blank" rel="noopener noreferrer" class="hist-badge hist-badge-base" onclick="event.stopPropagation()" title="View ${isSolana ? 'Solana' : 'Base'} Lock on ${isSolana ? 'Solana Explorer' : 'Basescan'}">
                  <span class="hist-tx-mono">${escapeHtml(shortBaseTx)}</span> ↗
                </a>
              </div>
            </div>
          ` : ''}

          <div class="hist-detail-row">
            <span class="hist-detail-label">Status:</span>
            <div class="hist-detail-val">
              <span class="hist-status-capsule-active">LOCKED ON-CHAIN</span>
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
        ${actionHtml ? `
          <div class="hist-card-actions">
            ${actionHtml}
          </div>
        ` : ''}
      </div>
    `;
}
