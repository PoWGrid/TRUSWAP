// --- WebSocket Orderbook, Mempool, Ledger & Event Router ---

function handleOrderbookEvent(type, data) {
  switch (type) {
    case 'orderbook_snapshot':
      if (typeof applyOrderbookSnapshot === 'function') applyOrderbookSnapshot(data);
      break;
    case 'order_added':
      if (typeof applyOrderAdded === 'function') applyOrderAdded(data);
      break;
    case 'order_removed':
      if (typeof applyOrderRemoved === 'function') {
        const removedId = (data && typeof data === 'object') ? (data.order_id || data.hash160 || '') : data;
        applyOrderRemoved(removedId);
      }
      break;
    case 'order_matched':
      if (typeof applyOrderMatched === 'function') applyOrderMatched(data);
      break;
  }
}

function handleMempoolMessage(data) {
  const txs = Array.isArray(data) ? data : (data && Array.isArray(data.transactions) ? data.transactions : []);
  const count = txs.length;
  mempoolData = { count, transactions: txs };

  setTextIfChanged('header-mempool-count', `${count} txs`);

  if (typeof renderMempoolRows === 'function' && currentFilter === 'mempool') {
    renderMempoolRows(txs);
  }
}

function handleSwapsLedgerMessage(data) {
  if (!data) return;
  historicalLedgerData = data;
  latestVerifiedHeight = Number(data.verified_height) || latestVerifiedHeight;
  latestTargetHeight = Number(data.target_height) || latestTargetHeight;
  latestSwapCount = Number(data.total_swaps) || (Array.isArray(data.swaps) ? data.swaps.length : 0);
  updateHeaderChainDisplay();

  if (currentFilter === 'history' && typeof renderTradeHistory === 'function') {
    renderTradeHistory();
  } else if (currentFilter === 'inprogress' && typeof renderInProgressRows === 'function') {
    renderInProgressRows();
  }
  if (typeof renderActiveSwapsTracker === 'function') {
    renderActiveSwapsTracker();
  }
  if (typeof updateAuditModalTimeline === 'function') {
    updateAuditModalTimeline();
  }
}

function handleSwapProgress(data) {
  if (!data) return;
  const step = Number(data.step) || 1;
  const status = Number(data.status) || 0;
  for (let s = 1; s <= 4; s++) {
    const el = document.getElementById(`step-${s}`);
    if (!el) continue;
    if (s < step || (s === step && status === 1)) {
      el.className = "step-item completed";
    } else if (s === step && status === 0) {
      el.className = "step-item active";
    } else {
      el.className = "step-item";
    }
  }
}

function handleAccountsEvent(type, data) {
  switch (type) {
    case 'vault_accounts':
      if (data && data.success && typeof renderAccountsList === 'function') {
        renderAccountsList(data.accounts);
      }
      break;
    case 'account_created':
      if (data && data.success) {
        if (typeof fetchAccountsList === 'function') fetchAccountsList();
        if (typeof showToast === 'function') showToast("✓ Created account: " + data.account.name);
      } else if (data && !data.success) {
        if (typeof showMiniAlert === 'function') {
          showMiniAlert(data.error || 'Failed to create account', 'Error', 'error');
        }
      }
      break;
    case 'account_switched':
      if (data && data.success && typeof onAccountSwitchedSuccess === 'function') {
        onAccountSwitchedSuccess(data.account);
      } else if (data && !data.success) {
        if (typeof revertOptimisticAccountSwitch === 'function') {
          revertOptimisticAccountSwitch(data.error || 'Failed to switch account');
        } else if (typeof showMiniAlert === 'function') {
          showMiniAlert(data.error || 'Failed to switch account', 'Error', 'error');
        }
      }
      break;
    case 'account_renamed':
      if (data && data.success) {
        if (typeof onAccountRenamedSuccess === 'function') {
          onAccountRenamedSuccess(data.account);
        } else {
          if (typeof fetchAccountsList === 'function') fetchAccountsList();
          if (data.account && typeof showToast === 'function') {
            showToast("✓ Renamed account to: " + data.account.name);
          }
        }
      } else if (data && !data.success) {
        if (typeof showMiniAlert === 'function') {
          showMiniAlert(data.error || 'Failed to rename account', 'Error', 'error');
        }
      }
      break;
    case 'account_deleted':
      if (data && data.success && typeof onAccountDeletedSuccess === 'function') {
        onAccountDeletedSuccess(data);
      } else if (data && !data.success) {
        if (typeof resetDeleteAccountButton === 'function') {
          resetDeleteAccountButton();
        }
        if (typeof showMiniAlert === 'function') {
          showMiniAlert(data.error || 'Failed to delete account', 'Error', 'error');
        }
      }
      break;
    case 'seed_imported':
      if (typeof resetImportSeedSubmitBtn === 'function') resetImportSeedSubmitBtn();
      if (data && data.success && typeof onSeedImportedSuccess === 'function') {
        onSeedImportedSuccess(data);
      } else if (data && !data.success) {
        const err = document.getElementById('import-seed-error');
        if (err) { err.style.display = 'block'; err.innerText = data.error || 'Failed to import seed'; }
      }
      break;
    case 'derive_preview_result':
      if (data && data.success !== false && Array.isArray(data.accounts) && data.accounts.length > 0 && typeof renderImportDerivePreviews === 'function') {
        renderImportDerivePreviews(data.accounts, data.offset);
      } else {
        const loadMoreBtn = document.getElementById('btn-load-more-derivations');
        if (loadMoreBtn) {
          loadMoreBtn.disabled = false;
          loadMoreBtn.innerText = 'Load More Accounts (+10)';
        }
        if (data && data.error) {
          const err = document.getElementById('import-seed-error');
          if (err) {
            err.style.display = 'block';
            err.innerText = data.error;
          }
        }
      }
      break;
  }
}

function handleJsonMessage(msg) {
  if (!msg || !msg.type) return;
  const data = msg.data;

  switch (msg.type) {
    case 'init':
      handleInitMessage(data);
      break;
    case 'vault':
      handleVaultMessage(data);
      break;
    case 'orderbook_snapshot':
    case 'order_added':
    case 'order_removed':
    case 'order_matched':
      handleOrderbookEvent(msg.type, data);
      break;
    case 'mempool':
      handleMempoolMessage(data);
      break;
    case 'swaps_ledger':
      handleSwapsLedgerMessage(data);
      break;
    case 'automation_log':
      if (typeof handleAutomationLog === 'function') handleAutomationLog(data);
      break;
    case 'automation_logs':
      if (typeof handleAutomationLogsList === 'function') handleAutomationLogsList(data);
      break;
    case 'swap_progress':
      handleSwapProgress(data);
      break;
    case 'swap_backups_restored':
      if (data && Number(data.restored_count) > 0 && ws && ws.readyState === WebSocket.OPEN) {
        const tok = window.SERVER_SESSION_TOKEN || sessionToken || "";
        ws.send(JSON.stringify({ action: "req_swaps_ledger", token: tok }));
        ws.send(JSON.stringify({ action: "req_vault_status", token: tok }));
      }
      break;
    case 'withdraw_result':
      handleWithdrawResult(data);
      break;
    case 'vault_export':
      handleVaultExportResult(data);
      break;
    case 'vault_accounts':
    case 'account_created':
    case 'account_switched':
    case 'account_renamed':
    case 'account_deleted':
    case 'seed_imported':
    case 'derive_preview_result':
      handleAccountsEvent(msg.type, data);
      break;
    case 'qr_frame':
      handleQrFrame(data);
      break;
    case 'qr_scanned':
      handleQrScanned(data);
      break;
    case 'qr_error':
      if (typeof handleQrError === 'function') {
        handleQrError(data);
      }
      break;
    case 'action_result':
      handleActionResult(data);
      break;
    case 'pong':
      break;
    default:
      console.debug("[WS] Unhandled message type:", msg.type, data);
  }
}

