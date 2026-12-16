let _lastAccountsRenderKey = '';

function renderAccountsList(accounts) {
  if (accounts && accounts.length > 0) {
    _accountsData = accounts;
    try {
      localStorage.setItem('truswap_accounts_cache', JSON.stringify(accounts));
    } catch (e) {}
  } else if (!_accountsData || _accountsData.length === 0) {
    _accountsData = accounts || [];
  }
  const containers = [
    document.getElementById('accounts-list-container'),
    document.getElementById('inpage-accounts-list-container')
  ].filter(Boolean);
  if (!containers.length) return;

  if (_accountsData.length === 0) {
    _lastAccountsRenderKey = '';
    containers.forEach(container => {
      setHtmlIfChanged(container, '<div style="text-align: center; color: var(--text-dim, #94a3b8); padding: 24px 0; font-size: 13px;">Loading accounts...</div>');
    });
    return;
  }

  const activeAcc = _accountsData.find(a => a.is_active);
  if (activeAcc) {
    _activeAccountIndex = activeAcc.index;
    const headerName = document.getElementById('header-account-name');
    if (headerName && headerName.textContent !== activeAcc.name) {
      headerName.textContent = activeAcc.name;
    }
  }

  const renderKey = JSON.stringify(_accountsData);
  const allPopulated = containers.every(c => c.children.length > 0 && c.dataset.accountsSig === renderKey);
  if (allPopulated && _lastAccountsRenderKey === renderKey) {
    return;
  }
  _lastAccountsRenderKey = renderKey;

  containers.forEach(container => {
    container.dataset.accountsSig = renderKey;
    container.innerHTML = '';
    _accountsData.forEach(acc => {
      const row = document.createElement('div');
      row.className = 'account-card-row' + (acc.is_active ? ' active' : '');

      // Card Header: Name + Active Badge on left, Action buttons on right
      const headerRow = document.createElement('div');
      headerRow.className = 'account-card-header';

      const titleGroup = document.createElement('div');
      titleGroup.className = 'account-card-title-group';
      const safeName = typeof escapeHtml === 'function' ? escapeHtml(acc.name) : acc.name;
      titleGroup.innerHTML = `<span class="account-title-text">${safeName}</span>` +
        (acc.is_active ? `<span class="account-active-badge">● ACTIVE</span>` : '');

      const actionsGroup = document.createElement('div');
      actionsGroup.className = 'account-card-actions';

      if (!acc.is_active) {
        const switchBtn = document.createElement('button');
        switchBtn.className = 'mecha-mini-btn';
        switchBtn.style.color = '#38bdf8';
        switchBtn.style.borderColor = 'rgba(56, 189, 248, 0.4)';
        switchBtn.innerText = 'Switch';
        switchBtn.onclick = (e) => { e.stopPropagation(); switchAccount(acc.index); };
        actionsGroup.appendChild(switchBtn);
      }

      const renameBtn = document.createElement('button');
      renameBtn.className = 'mecha-mini-btn';
      renameBtn.title = 'Rename Account';
      renameBtn.innerHTML = '<svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="margin-right: 3px; vertical-align: -1px;"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z"/></svg>Edit';
      renameBtn.onclick = (e) => { e.stopPropagation(); renameAccountPrompt(acc.index, acc.name); };
      actionsGroup.appendChild(renameBtn);

      if (_accountsData.length > 1) {
        const deleteBtn = document.createElement('button');
        deleteBtn.className = 'mecha-mini-btn mecha-mini-btn-danger';
        deleteBtn.title = 'Delete Account';
        deleteBtn.innerHTML = '<svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" style="margin-right: 3px; vertical-align: -1px;"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>Delete';
        deleteBtn.onclick = (e) => { e.stopPropagation(); promptDeleteAccount(acc.index, acc.name, acc.address, acc.base_address, acc.solana_address); };
        actionsGroup.appendChild(deleteBtn);
      }

      headerRow.appendChild(titleGroup);
      headerRow.appendChild(actionsGroup);

      // Addresses section: Clean TRU, Base & Solana rows
      const addrLines = document.createElement('div');
      addrLines.className = 'account-addr-lines';

      const addrRows = [
        { tagClass: 'tag-tru', tagText: 'TRU', title: 'Click to copy TRU address', raw: acc.address, toast: '✓ Copied TRU address' },
        { tagClass: 'tag-base', tagText: 'Base', title: 'Click to copy Base address', raw: acc.base_address, toast: '✓ Copied Base address' },
        { tagClass: 'tag-sol', tagText: 'SOL', title: 'Click to copy Solana address', raw: acc.solana_address, toast: '✓ Copied Solana address' },
      ];
      for (const row of addrRows) {
        const displayVal = row.raw || '—';
        const safeVal = typeof escapeHtml === 'function' ? escapeHtml(displayVal) : displayVal;
        const line = document.createElement('div');
        line.className = 'account-addr-line';
        line.title = row.title;
        line.innerHTML = `
          <span class="account-addr-tag ${row.tagClass}">${row.tagText}</span>
          <span class="account-addr-sep">|</span>
          <span class="account-addr-val">${safeVal}</span>
        `;
        line.onclick = (e) => {
          e.stopPropagation();
          if (row.raw && typeof copyToClipboard === 'function') {
            copyToClipboard(row.raw, row.toast);
          }
        };
        addrLines.appendChild(line);
      }

      row.appendChild(headerRow);
      row.appendChild(addrLines);
      container.appendChild(row);
    });
  });
}

