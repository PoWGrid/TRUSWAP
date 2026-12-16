  // Strict backdrop close for Take Order Modal: only close if click starts AND ends on backdrop
  const takeModalEl = document.getElementById('modal-take-order');
  if (takeModalEl) {
    let isTakeMouseDown = false;
    let isTakeTouchStart = false;

    takeModalEl.addEventListener('wheel', (e) => {
      if (e.target === takeModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    takeModalEl.addEventListener('mousedown', (e) => {
      isTakeMouseDown = (e.button === 0 && e.target === takeModalEl);
    });

    takeModalEl.addEventListener('mouseup', (e) => {
      if (isTakeMouseDown && e.button === 0 && e.target === takeModalEl) {
        closeTakeOrderModal();
      }
      isTakeMouseDown = false;
    });

    takeModalEl.addEventListener('touchstart', (e) => {
      isTakeTouchStart = (e.target === takeModalEl);
    }, { passive: true });

    takeModalEl.addEventListener('touchend', (e) => {
      if (isTakeTouchStart && e.target === takeModalEl) {
        closeTakeOrderModal();
      }
      isTakeTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isTakeMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isTakeTouchStart = false;
    });
  }

  // Strict backdrop close for TRU Tx Explorer Modal
  const truTxModalEl = document.getElementById('tru-tx-modal');
  if (truTxModalEl) {
    let isTxMouseDown = false;
    let isTxTouchStart = false;

    truTxModalEl.addEventListener('wheel', (e) => {
      if (e.target === truTxModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    truTxModalEl.addEventListener('mousedown', (e) => {
      isTxMouseDown = (e.button === 0 && e.target === truTxModalEl);
    });

    truTxModalEl.addEventListener('mouseup', (e) => {
      if (isTxMouseDown && e.button === 0 && e.target === truTxModalEl) {
        closeTruTxModal();
      }
      isTxMouseDown = false;
    });

    truTxModalEl.addEventListener('touchstart', (e) => {
      isTxTouchStart = (e.target === truTxModalEl);
    }, { passive: true });

    truTxModalEl.addEventListener('touchend', (e) => {
      if (isTxTouchStart && e.target === truTxModalEl) {
        closeTruTxModal();
      }
      isTxTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isTxMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isTxTouchStart = false;
    });
  }

  // Strict backdrop close for Process Audit Modal: only close if click starts AND ends on backdrop
  const auditModalEl = document.getElementById('automation-audit-modal');
  if (auditModalEl) {
    let isAuditMouseDown = false;
    let isAuditTouchStart = false;

    auditModalEl.addEventListener('wheel', (e) => {
      if (e.target === auditModalEl) {
        e.preventDefault();
      }
    }, { passive: false });

    auditModalEl.addEventListener('mousedown', (e) => {
      isAuditMouseDown = (e.button === 0 && e.target === auditModalEl);
    });

    auditModalEl.addEventListener('mouseup', (e) => {
      if (isAuditMouseDown && e.button === 0 && e.target === auditModalEl) {
        if (typeof closeAutomationAuditModal === 'function') closeAutomationAuditModal();
      }
      isAuditMouseDown = false;
    });

    auditModalEl.addEventListener('touchstart', (e) => {
      isAuditTouchStart = (e.target === auditModalEl);
    }, { passive: true });

    auditModalEl.addEventListener('touchend', (e) => {
      if (isAuditTouchStart && e.target === auditModalEl) {
        if (typeof closeAutomationAuditModal === 'function') closeAutomationAuditModal();
      }
      isAuditTouchStart = false;
    });

    window.addEventListener('mouseup', () => {
      isAuditMouseDown = false;
    });
    window.addEventListener('touchend', () => {
      isAuditTouchStart = false;
    });

    // Close button ('X') explicit click and touchend handlers
    const closeBtn = document.getElementById('audit-modal-close-btn') || auditModalEl.querySelector('.audit-modal-close-btn');
    if (closeBtn) {
      closeBtn.addEventListener('click', (e) => {
        e.preventDefault();
        e.stopPropagation();
        if (typeof closeAutomationAuditModal === 'function') closeAutomationAuditModal();
      });
      closeBtn.addEventListener('touchend', (e) => {
        e.preventDefault();
        e.stopPropagation();
        if (typeof closeAutomationAuditModal === 'function') closeAutomationAuditModal();
      });
    }
  }

  // Escape key closes modals
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      const modal = document.getElementById('vault-modal');
      if (modal && modal.classList.contains('open')) {
        closeVaultModal();
      }
      const baseModal = document.getElementById('base-vault-modal');
      if (baseModal && baseModal.classList.contains('open')) {
        closeBaseModal();
      }
      const solanaModal = document.getElementById('solana-vault-modal');
      if (solanaModal && solanaModal.classList.contains('open')) {
        if (typeof closeSolanaModal === 'function') closeSolanaModal();
      }
      const takeModal = document.getElementById('modal-take-order');
      if (takeModal && (takeModal.classList.contains('open') || takeModal.style.display !== 'none')) {
        closeTakeOrderModal();
      }
      const truTxModal = document.getElementById('tru-tx-modal');
      if (truTxModal && (truTxModal.classList.contains('open') || truTxModal.style.display !== 'none')) {
        closeTruTxModal();
      }
      const auditModal = document.getElementById('automation-audit-modal');
      if (auditModal && (auditModal.classList.contains('open') || auditModal.style.display !== 'none')) {
        if (typeof closeAutomationAuditModal === 'function') closeAutomationAuditModal();
      }
      const scModal = document.getElementById('modal-security-cockpit');
      if (scModal && (scModal.classList.contains('open') || scModal.style.display !== 'none')) {
        if (typeof closeSecurityCockpitModal === 'function') closeSecurityCockpitModal();
      }
      const accModal = document.getElementById('modal-account-manager');
      if (accModal && (accModal.classList.contains('open') || accModal.style.display !== 'none')) {
        if (typeof closeAccountManagerModal === 'function') closeAccountManagerModal();
      }
      const importModal = document.getElementById('modal-import-seed');
      if (importModal && (importModal.classList.contains('open') || importModal.style.display !== 'none')) {
        if (typeof closeImportSeedModal === 'function') closeImportSeedModal();
      }
      const delModal = document.getElementById('modal-delete-account');
      if (delModal && (delModal.classList.contains('open') || delModal.style.display !== 'none')) {
        if (typeof closeDeleteAccountModal === 'function') closeDeleteAccountModal();
      }
      const qrModal = document.getElementById('qr-scanner-modal');
      if (qrModal && qrModal.style.display !== 'none') {
        if (typeof closeQrScanner === 'function') closeQrScanner();
      }
    }
  });

  // Initial bootstrap snapshots (all subsequent updates stream via WebSocket pushes)
  setTimeout(fetchVaultStatus, 400);
  setTimeout(fetchAccountsList, 400);
  setTimeout(updateScannerTelemetry, 300);
  setTimeout(fetchMempoolData, 400);
  setTimeout(updateAvailableBalanceLabel, 500);

  // Initialize mobile tab navigation
  const initialHash = window.location.hash;
  if (initialHash === '#swap') {
    handleMobileNav('swap');
  } else if (initialHash === '#account') {
    handleMobileNav('account');
  } else {
    handleMobileNav('wallets');
  }

  window.addEventListener('hashchange', () => {
    const h = window.location.hash;
    if (h === '#swap') handleMobileNav('swap');
    else if (h === '#account') handleMobileNav('account');
    else if (h === '#wallets') handleMobileNav('wallets');
  });
});

// --- Mobile Bottom Navigation Logic ---
function handleMobileNav(section) {
  const validSections = ['wallets', 'swap', 'account'];
  if (!validSections.includes(section)) return;

  const items = document.querySelectorAll('.mobile-nav-item');
  items.forEach(it => it.classList.remove('active'));

  const navItem = document.getElementById('mob-nav-' + section);
  if (navItem) navItem.classList.add('active');

  // Set active tab on document.body for responsive CSS display
  document.body.classList.remove('mobile-tab-wallets', 'mobile-tab-swap', 'mobile-tab-account');
  document.body.classList.add('mobile-tab-' + section);

  // Close desktop account modal if open
  if (typeof closeAccountManagerModal === 'function') {
    closeAccountManagerModal();
  }

  // Preserve navigation state in URL hash
  if (window.history && window.history.replaceState) {
    window.history.replaceState(null, '', '#' + section);
  }

  if (section === 'wallets') {
    if (typeof fetchVaultStatus === 'function') {
      fetchVaultStatus(true);
    }
  } else if (section === 'account') {
    if (typeof fetchAccountsList === 'function') {
      fetchAccountsList();
    }
  } else if (section === 'swap') {
    if (typeof adjustButtonContentFit === 'function') {
      setTimeout(adjustButtonContentFit, 60);
    }
  }

  // Scroll to top of the selected section view
  window.scrollTo({ top: 0, behavior: 'instant' });
}

window.handleMobileNav = handleMobileNav;

