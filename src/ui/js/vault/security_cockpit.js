function openSecurityCockpitModal() {
  document.body.classList.add('modal-open');
  const modal = document.getElementById('modal-security-cockpit');
  if (modal) {
    modal.style.display = 'flex';
    modal.classList.add('open');
  }
  const tierEl = document.getElementById('sc-hw-tier-desc');
  if (tierEl) {
    tierEl.innerText = _lastHwSecurityStatus || "Detecting...";
  }
  const cipherEl = document.getElementById('sc-cipher-desc');
  if (cipherEl) {
    cipherEl.innerText = _lastCipherStatus || "AES-256-GCM";
  }
  const ramLockEl = document.getElementById('sc-ram-lock-desc');
  if (ramLockEl) {
    ramLockEl.innerText = (typeof _lastRamLockStatus !== 'undefined' && _lastRamLockStatus)
      ? _lastRamLockStatus
      : ((typeof vaultData !== 'undefined' && vaultData && vaultData.ram_lock_status) || "Detecting...");
  }
  const antiDumpEl = document.getElementById('sc-anti-dump-desc');
  if (antiDumpEl) {
    antiDumpEl.innerText = (typeof _lastAntiDumpStatus !== 'undefined' && _lastAntiDumpStatus)
      ? _lastAntiDumpStatus
      : ((typeof vaultData !== 'undefined' && vaultData && vaultData.anti_dump_status) || "Detecting...");
  }
  const tpmWarnEl = document.getElementById('sc-tpm-warning');
  if (tpmWarnEl && typeof _lastTpmWarning !== 'undefined') {
    if (_lastTpmWarning) {
      tpmWarnEl.style.display = 'block';
      tpmWarnEl.innerText = _lastTpmWarning;
    } else {
      tpmWarnEl.style.display = 'none';
    }
  }
}

function closeSecurityCockpitModal() {
  document.body.classList.remove('modal-open');
  const modal = document.getElementById('modal-security-cockpit');
  if (modal) {
    modal.classList.remove('open');
    modal.style.display = 'none';
  }
}

window.openSecurityCockpitModal = openSecurityCockpitModal;
window.closeSecurityCockpitModal = closeSecurityCockpitModal;
window.openAccountManagerModal = openAccountManagerModal;
window.closeAccountManagerModal = closeAccountManagerModal;
window.openImportSeedModal = openImportSeedModal;
window.closeImportSeedModal = closeImportSeedModal;
window.submitImportSeed = submitImportSeed;
window.createNewAccountPrompt = createNewAccountPrompt;
window.renameAccountPrompt = renameAccountPrompt;
window.onAccountRenamedSuccess = onAccountRenamedSuccess;
window.switchAccount = switchAccount;
window.renderAccountsList = renderAccountsList;
window.onAccountSwitchedSuccess = onAccountSwitchedSuccess;
window.onSeedImportedSuccess = onSeedImportedSuccess;
window.renderImportDerivePreviews = renderImportDerivePreviews;
window.loadMoreDerivations = loadMoreDerivations;
window.fetchDerivePreview = fetchDerivePreview;
window.onImportSeedInputChanged = onImportSeedInputChanged;
window.promptDeleteAccount = promptDeleteAccount;
window.closeDeleteAccountModal = closeDeleteAccountModal;
window.onDeleteAccountCheckboxChange = onDeleteAccountCheckboxChange;
window.executeDeleteAccount = executeDeleteAccount;
window.onAccountDeletedSuccess = onAccountDeletedSuccess;


