// --- Account Manager & Seed Import ---
let _accountsData = [];
try {
  _accountsData = JSON.parse(localStorage.getItem('truswap_accounts_cache') || '[]');
} catch (e) {}
let _activeAccountIndex = 0;

function openAccountManagerModal() {
  if (window.matchMedia('(max-width: 768px)').matches) {
    if (typeof handleMobileNav === 'function') {
      handleMobileNav('account');
      return;
    }
  }
  document.body.classList.add('modal-open');
  const modal = document.getElementById('modal-account-manager');
  if (modal) {
    modal.style.display = 'flex';
    fetchAccountsList();
  }
}

function closeAccountManagerModal() {
  document.body.classList.remove('modal-open');
  const modal = document.getElementById('modal-account-manager');
  if (modal) modal.style.display = 'none';
}

let _selectedImportDerivationIndex = 0;
let _derivePreviewDebounce = null;
let _currentImportPhrase = '';
let _loadedDerivationAccounts = [];

function openImportSeedModal() {
  closeAccountManagerModal();
  if (typeof toggleSecureFlag === 'function') toggleSecureFlag(true);
  _selectedImportDerivationIndex = 0;
  _currentImportPhrase = '';
  _loadedDerivationAccounts = [];
  const modal = document.getElementById('modal-import-seed');
  if (modal) {
    document.body.classList.add('modal-open');
    modal.classList.add('open');
    modal.style.display = 'flex';
    const nameInput = document.getElementById('import-seed-name');
    if (nameInput) nameInput.value = '';
    const input = document.getElementById('import-seed-input');
    if (input) {
      input.value = '';
      input.focus();
      if (!input.dataset.previewBound) {
        input.addEventListener('input', onImportSeedInputChanged);
        input.addEventListener('paste', () => setTimeout(onImportSeedInputChanged, 50));
        input.dataset.previewBound = "true";
      }
    }
    const err = document.getElementById('import-seed-error');
    if (err) err.style.display = 'none';
    const previewSec = document.getElementById('import-seed-preview-section');
    if (previewSec) previewSec.style.display = 'none';
    const listEl = document.getElementById('import-seed-accounts-list');
    if (listEl) listEl.innerHTML = '';
  }
}

function normalizeSeedPhraseInput(raw) {
  return String(raw || '').trim().toLowerCase().split(/\s+/).filter(w => w.length > 0).join(' ');
}

function onImportSeedInputChanged() {
  const input = document.getElementById('import-seed-input');
  if (!input) return;
  const errBox = document.getElementById('import-seed-error');
  if (errBox) {
    errBox.style.display = 'none';
    errBox.textContent = '';
  }
  const phrase = normalizeSeedPhraseInput(input.value);
  const words = phrase ? phrase.split(' ') : [];

  const previewSec = document.getElementById('import-seed-preview-section');
  if (words.length !== 12 && words.length !== 24) {
    if (previewSec) previewSec.style.display = 'none';
    _selectedImportDerivationIndex = 0;
    _currentImportPhrase = '';
    _loadedDerivationAccounts = [];
    return;
  }

  if (phrase === _currentImportPhrase && _loadedDerivationAccounts.length > 0) {
    return;
  }

  _selectedImportDerivationIndex = 0;
  _currentImportPhrase = phrase;
  _loadedDerivationAccounts = [];

  if (_derivePreviewDebounce) clearTimeout(_derivePreviewDebounce);
  _derivePreviewDebounce = setTimeout(() => {
    fetchDerivePreview(phrase, 0, 10);
  }, 200);
}

async function fetchDerivePreview(phrase, offset, count) {
  if (typeof offset !== 'number') offset = 0;
  if (typeof count !== 'number') count = 10;

  const loadMoreBtn = document.getElementById('btn-load-more-derivations');
  if (loadMoreBtn && offset > 0) {
    loadMoreBtn.disabled = true;
    loadMoreBtn.innerText = 'Deriving accounts...';
  }

  const tok = window.SERVER_SESSION_TOKEN || window.sessionToken || (typeof sessionToken !== 'undefined' ? sessionToken : "") || "";

  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_derive_preview',
      payload: { phrase: phrase, count: count, offset: offset },
      token: tok
    }));
  } else {
    try {
      const res = await fetch('/api/vault/derive_preview', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Session-Token': tok
        },
        body: JSON.stringify({ phrase: phrase, count: count, offset: offset })
      });
      const data = await res.json();
      if (data.status === 'ok' && data.accounts) {
        renderImportDerivePreviews(data.accounts, typeof data.offset === 'number' ? data.offset : offset);
      } else {
        if (loadMoreBtn && offset > 0) {
          loadMoreBtn.disabled = false;
          loadMoreBtn.innerText = 'Load More Accounts (+10)';
        }
        const errBox = document.getElementById('import-seed-error');
        if (errBox && data && (data.error || data.message)) {
          errBox.textContent = data.error || data.message;
          errBox.style.display = 'block';
        }
      }
    } catch (e) {
      console.error("Failed to fetch derivation preview:", e);
      if (loadMoreBtn && offset > 0) {
        loadMoreBtn.disabled = false;
        loadMoreBtn.innerText = 'Load More Accounts (+10)';
      }
    }
  }
}

function loadMoreDerivations() {
  const nextOffset = _loadedDerivationAccounts.length;
  if (nextOffset >= 1000) return;
  if (!_currentImportPhrase) {
    const input = document.getElementById('import-seed-input');
    if (input) _currentImportPhrase = normalizeSeedPhraseInput(input.value);
  }
  if (_currentImportPhrase) {
    const count = Math.min(10, 1000 - nextOffset);
    fetchDerivePreview(_currentImportPhrase, nextOffset, count);
  }
}

function renderImportDerivePreviews(accounts, offset) {
  const previewSec = document.getElementById('import-seed-preview-section');
  const listEl = document.getElementById('import-seed-accounts-list');
  if (!previewSec || !listEl) return;

  if (typeof offset !== 'number') offset = 0;

  if (offset > 0) {
    const existingIndices = new Set(_loadedDerivationAccounts.map(a => a.index));
    for (const acc of (accounts || [])) {
      if (!existingIndices.has(acc.index)) {
        _loadedDerivationAccounts.push(acc);
      }
    }
  } else {
    _loadedDerivationAccounts = (accounts || []).slice();
  }

  if (!_loadedDerivationAccounts.length) {
    previewSec.style.display = 'none';
    return;
  }

  listEl.innerHTML = '';
  _loadedDerivationAccounts.forEach(acc => {
    const item = document.createElement('div');
    const isSelected = (acc.index === _selectedImportDerivationIndex);
    item.className = 'import-account-preview-item' + (isSelected ? ' selected' : '');
    item.onclick = () => {
      _selectedImportDerivationIndex = acc.index;
      document.querySelectorAll('.import-account-preview-item').forEach(el => {
        el.classList.remove('selected');
        const badge = el.querySelector('.import-account-preview-badge');
        if (badge) badge.style.display = 'none';
      });
      item.classList.add('selected');
      const badge = item.querySelector('.import-account-preview-badge');
      if (badge) badge.style.display = 'inline-block';
    };

    item.innerHTML = `
      <div class="import-account-preview-header">
        <span class="import-account-preview-name">Index #${acc.index}</span>
        <span class="import-account-preview-badge" style="${isSelected ? '' : 'display:none;'}">✓ Selected</span>
      </div>
      <div class="import-account-preview-addr"><span style="color:#94a3b8;font-weight:600;min-width:38px;display:inline-block;">TRU:</span> <span style="color:#f8fafc;">${escapeHtml(acc.tru_address)}</span></div>
      <div class="import-account-preview-addr"><span style="color:#94a3b8;font-weight:600;min-width:38px;display:inline-block;">Base:</span> <span style="color:#38bdf8;">${escapeHtml(acc.base_address)}</span></div>
      <div class="import-account-preview-addr"><span style="color:#94a3b8;font-weight:600;min-width:38px;display:inline-block;">SOL:</span> <span style="color:#14F195;">${escapeHtml(acc.solana_address)}</span></div>
    `;
    listEl.appendChild(item);
  });

  const maxReached = _loadedDerivationAccounts.length >= 1000 ||
    (_loadedDerivationAccounts.length > 0 && _loadedDerivationAccounts[_loadedDerivationAccounts.length - 1].index >= 999);
  if (!maxReached) {
    const loadMoreWrap = document.createElement('div');
    loadMoreWrap.style.cssText = 'text-align: center; padding: 10px 0 4px 0;';
    loadMoreWrap.innerHTML = `
      <button type="button" id="btn-load-more-derivations" class="import-load-more-btn mecha-mini-btn" style="height: 32px; padding: 0 16px; font-size: 0.8rem; font-weight: 700; width: 100%; justify-content: center;" onclick="loadMoreDerivations()">
        Load More Accounts (+10)
      </button>
    `;
    listEl.appendChild(loadMoreWrap);
  }

  previewSec.style.display = 'block';
}

function closeImportSeedModal() {
  if (_derivePreviewDebounce) {
    clearTimeout(_derivePreviewDebounce);
    _derivePreviewDebounce = null;
  }
  if (typeof toggleSecureFlag === 'function') toggleSecureFlag(false);
  if (typeof resetImportSeedSubmitBtn === 'function') resetImportSeedSubmitBtn();
  _selectedImportDerivationIndex = 0;
  _currentImportPhrase = '';
  _loadedDerivationAccounts = [];
  const input = document.getElementById('import-seed-input');
  if (input) input.value = '';
  const nameInput = document.getElementById('import-seed-name');
  if (nameInput) nameInput.value = '';
  const err = document.getElementById('import-seed-error');
  if (err) {
    err.style.display = 'none';
    err.innerText = '';
  }
  const previewSec = document.getElementById('import-seed-preview-section');
  if (previewSec) previewSec.style.display = 'none';
  const listEl = document.getElementById('import-seed-accounts-list');
  if (listEl) listEl.innerHTML = '';
  document.body.classList.remove('modal-open');
  const modal = document.getElementById('modal-import-seed');
  if (modal) {
    modal.classList.remove('open');
    modal.style.display = 'none';
  }
}

async function fetchAccountsList() {
  window._accountsInitFetched = true;
  if (typeof _accountsData !== 'undefined' && _accountsData && _accountsData.length > 0) {
    renderAccountsList(_accountsData);
  } else {
    renderAccountsList([]);
  }
  const tok = window.SERVER_SESSION_TOKEN || window.sessionToken || (typeof sessionToken !== 'undefined' ? sessionToken : "") || "";
  if (window.truswapSocket && window.truswapSocket.readyState === WebSocket.OPEN) {
    window.truswapSocket.send(JSON.stringify({
      action: 'req_vault_accounts',
      token: tok
    }));
    return;
  }
  try {
    const res = await fetch('/api/vault/accounts', {
      headers: { 'X-Session-Token': tok }
    });
    const data = await res.json();
    if (data.status === 'ok' && data.accounts) {
      renderAccountsList(data.accounts);
    }
  } catch (e) {
    console.debug("REST fetch accounts fallback error:", e);
  }
}

