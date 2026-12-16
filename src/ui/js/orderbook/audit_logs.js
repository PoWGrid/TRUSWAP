// ============================================================================
// AUTOMATION LOGS & AUDIT MODAL (PROCESS OVERLAY)
// ============================================================================
window.automationLogs = [];
let activeAuditModalHash = null;
let auditAutoScroll = true;

function isLogMatchingSwap(line, swap, cleanHash) {
  if (!line || !cleanHash) return false;
  const l = line.toLowerCase();
  const shortH = cleanHash.slice(0, 8);

  const orderId = String((swap && (swap.id || swap.order_id)) || '').replace(/^0x/, '').toLowerCase();
  const shortOrder = orderId ? orderId.slice(0, 8) : '';
  const truTx = String((swap && swap.txid) || '').replace(/^0x/, '').toLowerCase();
  const shortTruTx = truTx ? truTx.slice(0, 16) : '';
  const baseSwapId = String((swap && swap.base_swap_id) || '').replace(/^0x/, '').toLowerCase();
  const shortBaseSwap = baseSwapId ? baseSwapId.slice(0, 8) : '';
  const baseLockTx = String((swap && swap.base_lock_tx) || '').replace(/^0x/, '').toLowerCase();
  const shortBaseTx = baseLockTx ? baseLockTx.slice(0, 10) : '';
  const claimTx = String((swap && (swap.spent_by_txid || swap.claim_txid)) || '').replace(/^0x/, '').toLowerCase();
  const shortClaimTx = claimTx ? claimTx.slice(0, 16) : '';

  // If the log explicitly mentions a different hash160, strictly reject
  const hashMatch = l.match(/hash160[=:\s]+0x?([a-f0-9]{8,})/i) || l.match(/\(hash(?:160)?:?\s*0x?([a-f0-9]{8,})\)/i) || l.match(/\(0x([a-f0-9]{8,})\.\.\.\)/i) || l.match(/hash:\s*0x?([a-f0-9]{8,})/i);
  if (hashMatch && hashMatch[1]) {
    const refH = hashMatch[1].toLowerCase();
    if (!refH.startsWith(shortH) && !shortH.startsWith(refH.slice(0, 8))) {
      return false;
    }
  }

  // If the log explicitly mentions a different order id, reject
  const orderMatch = l.match(/order\s+0x?([a-f0-9]{8,})/i);
  if (orderMatch && orderMatch[1] && shortOrder) {
    const refO = orderMatch[1].toLowerCase();
    if (!refO.startsWith(shortOrder) && !shortOrder.startsWith(refO.slice(0, 8))) {
      return false;
    }
  }

  // Match identifiers
  if (shortH && l.includes(shortH)) return true;
  if (shortOrder && l.includes(shortOrder)) return true;
  if (shortTruTx && l.includes(shortTruTx)) return true;
  if (shortBaseSwap && l.includes(shortBaseSwap)) return true;
  if (shortBaseTx && l.includes(shortBaseTx)) return true;
  if (shortClaimTx && l.includes(shortClaimTx)) return true;

  return false;
}

function getLogsForSwap(swapOrHash) {
  if (!swapOrHash) return [];
  const cleanH = typeof swapOrHash === 'string'
    ? swapOrHash.replace(/^0x/, '').toLowerCase()
    : String(swapOrHash.hash160_hex || swapOrHash.hash160 || '').replace(/^0x/, '').toLowerCase();

  const swap = (typeof swapOrHash === 'object' && swapOrHash !== null)
    ? swapOrHash
    : findAuditModalSwap(cleanH);

  const logs = Array.isArray(window.automationLogs) ? window.automationLogs : [];
  return logs.filter(l => isLogMatchingSwap(l, swap, cleanH));
}

function handleAutomationLog(data) {
  if (!data) return;
  const raw = typeof data === 'string' ? data : (data.entry || data.msg || '');
  const entry = String(raw || '').trim();
  if (!entry) return;

  // Deduplicate exact consecutive events
  if (window.automationLogs.length > 0) {
    const last = window.automationLogs[window.automationLogs.length - 1];
    if (last === entry) {
      return;
    }
  }

  window.automationLogs.push(entry);
  if (window.automationLogs.length > 350) {
    window.automationLogs.shift();
  }

  // Update in-progress mini-logs for matching active swaps
  const activeSwaps = typeof getActiveInProgressSwaps === 'function' ? getActiveInProgressSwaps() : [];
  activeSwaps.forEach(s => {
    const cleanHash = String(s.hash160_hex || s.hash160 || '').replace(/^0x/, '').toLowerCase();
    const previewEl = document.getElementById(`deal-log-preview-${cleanHash}`);
    if (previewEl) {
      previewEl.innerText = getLatestAutomationLogForSwap(s);
    }
  });

  // If audit modal is currently open, append line in real time ONLY IF it belongs to activeAuditModalHash
  const consoleEl = document.getElementById('audit-modal-console');
  if (consoleEl && activeAuditModalHash) {
    const swap = findAuditModalSwap(activeAuditModalHash);
    if (isLogMatchingSwap(entry, swap, activeAuditModalHash)) {
      if (consoleEl.innerHTML.includes('No telemetry events logged yet') || consoleEl.innerHTML.includes('No daemon events logged yet')) {
        consoleEl.innerHTML = '';
      }
      const lineEl = document.createElement('div');
      lineEl.className = 'audit-log-line ' + getLogLineClass(entry);
      lineEl.innerHTML = formatAuditLogLine(entry);
      consoleEl.appendChild(lineEl);
      if (auditAutoScroll) {
        consoleEl.scrollTop = consoleEl.scrollHeight;
      }
      if (typeof updateAuditModalTimeline === 'function') {
        updateAuditModalTimeline();
      }
    }
  }
}

function handleAutomationLogsList(logs) {
  if (Array.isArray(logs)) {
    const cleaned = [];
    for (const item of logs) {
      const s = String(item || '').trim();
      if (!s) continue;
      if (cleaned.length === 0 || cleaned[cleaned.length - 1] !== s) {
        cleaned.push(s);
      }
    }
    window.automationLogs = cleaned.slice(-350);

    const activeSwaps = typeof getActiveInProgressSwaps === 'function' ? getActiveInProgressSwaps() : [];
    activeSwaps.forEach(s => {
      const cleanHash = String(s.hash160_hex || s.hash160 || '').replace(/^0x/, '').toLowerCase();
      const previewEl = document.getElementById(`deal-log-preview-${cleanHash}`);
      if (previewEl) {
        previewEl.innerText = getLatestAutomationLogForSwap(s);
      }
    });

    if (activeAuditModalHash) {
      renderAutomationConsole();
      if (typeof updateAuditModalTimeline === 'function') {
        updateAuditModalTimeline();
      }
    }
  }
}

function getLogLineClass(line) {
  const text = String(line || '');
  if (text.includes('✓') || text.includes('Claimed') || text.includes('Broadcast') || text.includes('Confirmed') || text.includes('Complete') || text.includes('Settled') || text.includes('Locked on') || text.includes('Auto-locked') || text.includes('swept') || text.includes('Refund complete')) {
    return 'log-success';
  }
  if (text.includes('Waiting') || text.includes('Awaiting') || text.includes('Pending') || text.includes('WARN') || text.includes('deferred') || text.includes('skipped') || text.includes('retry')) {
    return 'log-warn';
  }
  if (text.includes('✗') || text.includes('Failed') || text.includes('ERROR') || text.includes('Error:') || text.includes('error') || text.includes('Aborted') || text.includes('SECURITY DEFENSE') || text.includes('Blocked') || text.includes('Refusing')) {
    return 'log-error';
  }
  return 'log-info';
}

function getLatestAutomationLogForSwap(s) {
  const swapLogs = getLogsForSwap(s);
  if (swapLogs.length > 0) {
    const raw = String(swapLogs[swapLogs.length - 1] || '');
    // Strip leading bracketed timestamps like [21:18:19] for clean mini preview
    let cleaned = raw.replace(/^\[\d{1,2}:\d{2}(?::\d{2})?\]\s*/, '').trim();
    // Compact verbose repeated phrases so preview fits cleanly on mobile screens
    cleaned = cleaned
      .replace(/^\s*\[(?:Seller|Buyer|P2P|Auto)\s*Guard\]\s*/i, ' ')
      .replace(/\s+on Base HTLC Contract/gi, ' on Base')
      .replace(/\s+on Base HTLC/gi, ' on Base')
      .replace(/\s*\(0x[a-fA-F0-9]{3,}\.\.\.[^)]*\)/g, '')
      .replace(/,\s*waiting for Buyer Base USDC lock\.?/i, ' -> wait USDC')
      .replace(/Waiting for Buyer Base USDC lock/i, 'Waiting for USDC')
      .replace(/TRU lock broadcasted/i, 'TRU locked')
      .replace(/\s*Continuous chain verification active\.?/gi, '')
      .trim();
    return cleaned;
  }

  // Fallback to state-derived status
  const confs = Number(s.confirmations) || 0;
  if (s.status === 'Claimed' || s.is_spent || s.base_claimed) {
    return `Swap Settled & Finalized`;
  }
  if (confs >= 6) {
    return ` 6/6 TRU Safe (Settling)`;
  }
  if (confs > 0) {
    return ` Confirmed: ${confs}/6 blocks`;
  }
  if (s.txid) {
    return ` Mining TRU block...`;
  }
  return ` Engine Active`;
}

