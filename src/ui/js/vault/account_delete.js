// --- Delete Account Flow ---
let _accountPendingDelete = null;

function promptDeleteAccount(index, name, truAddress, baseAddress, solanaAddress) {
  if (_accountsData.length <= 1) {
    if (typeof showMiniAlert === 'function') {
      showMiniAlert("Cannot delete the only remaining account in the vault.", "Error", "warning");
    }
    return;
  }
  _accountPendingDelete = { index, name, truAddress, baseAddress, solanaAddress };

  const nameEl = document.getElementById('delete-account-name-label');
  if (nameEl) nameEl.innerText = name || ('Account ' + (index + 1));
  const truEl = document.getElementById('delete-account-tru-label');
  if (truEl) truEl.innerText = 'TRU: ' + (truAddress || '...');
  const baseEl = document.getElementById('delete-account-base-label');
  if (baseEl) baseEl.innerText = 'Base: ' + (baseAddress || '...');
  const solEl = document.getElementById('delete-account-sol-label');
  if (solEl) solEl.innerText = 'Solana: ' + (solanaAddress || '...');

  const cb = document.getElementById('delete-account-confirm-cb');
  if (cb) cb.checked = false;
  resetDeleteAccountButton();

  const modal = document.getElementById('modal-delete-account');
  if (modal) {
    document.body.classList.add('modal-open');
    modal.classList.add('open');
    modal.style.display = 'flex';
  }
}

function resetDeleteAccountButton() {
  const cb = document.getElementById('delete-account-confirm-cb');
  const btn = document.getElementById('delete-account-submit-btn');
  if (btn) {
    btn.disabled = !(cb && cb.checked);
    btn.innerHTML = `
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="margin-right: 4px; vertical-align: -1px;">
        <polyline points="3 6 5 6 21 6"></polyline>
        <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path>
      </svg>
      <span>Delete Account</span>
    `;
  }
}

function closeDeleteAccountModal() {
  _accountPendingDelete = null;
  const modal = document.getElementById('modal-delete-account');
  if (modal) {
    modal.classList.remove('open');
    modal.style.display = 'none';
  }
  const cb = document.getElementById('delete-account-confirm-cb');
  if (cb) cb.checked = false;
  resetDeleteAccountButton();
  const accMgr = document.getElementById('modal-account-manager');
  const accMgrVisible = Boolean(accMgr && accMgr.style.display && accMgr.style.display !== 'none');
  if (!document.querySelector('.modal-backdrop.open') && !accMgrVisible) {
    document.body.classList.remove('modal-open');
  }
}

function onDeleteAccountCheckboxChange(isChecked) {
  const btn = document.getElementById('delete-account-submit-btn');
  if (btn) {
    btn.disabled = !isChecked;
  }
}

async function executeDeleteAccount() {
  if (!_accountPendingDelete) return;
  const cb = document.getElementById('delete-account-confirm-cb');
  if (!cb || !cb.checked) {
    if (typeof showMiniAlert === 'function') {
      showMiniAlert("Please check the confirmation box before deleting.", "Notice", "warning");
    }
    return;
  }

  const { index, name } = _accountPendingDelete;
  const btn = document.getElementById('delete-account-submit-btn');
  if (btn) {
    btn.disabled = true;
    btn.innerText = 'Deleting...';
  }

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_delete_account',
      payload: { index: index },
      token: window.SERVER_SESSION_TOKEN || window.sessionToken || ""
    }));
  } else {
    try {
      const res = await fetch('/api/vault/accounts/delete', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Session-Token': window.SERVER_SESSION_TOKEN || window.sessionToken || ""
        },
        body: JSON.stringify({ index: index })
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok && data.status === 'ok') {
        onAccountDeletedSuccess({ success: true, active_account: data.active_account, deleted_index: index });
      } else {
        if (typeof showMiniAlert === 'function') {
          showMiniAlert(data.message || data.error || "Failed to delete account", "Error", "error");
        }
        resetDeleteAccountButton();
      }
    } catch (e) {
      console.error("Delete account error:", e);
      if (typeof showMiniAlert === 'function') {
        showMiniAlert("Network error while deleting account", "Error", "error");
      }
      resetDeleteAccountButton();
    }
  }
}

function onAccountDeletedSuccess(data) {
  closeDeleteAccountModal();
  showToast("✓ Account deleted successfully");
  if (data && data.active_account) {
    onAccountSwitchedSuccess(data.active_account);
  } else {
    fetchAccountsList();
  }
}

window.resetDeleteAccountButton = resetDeleteAccountButton;

