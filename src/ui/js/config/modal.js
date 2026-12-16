// --- Cyberpunk / Mecha Mini-Modal Dialog System ---
let _miniModalResolver = null;

function showMiniModal(options = {}) {
  initMiniModalHandlers();
  const {
    title = 'Notice',
    message = '',
    type = 'info',
    confirmText = 'OK',
    cancelText = null,
    showInput = false,
    inputPlaceholder = '',
    inputValue = '',
    allowBackdropClose = true,
  } = options;

  return new Promise((resolve) => {
    _miniModalResolver = resolve;

    const backdrop = document.getElementById('mini-modal-backdrop');
    const titleEl = document.getElementById('mini-modal-title');
    const iconEl = document.getElementById('mini-modal-icon');
    const msgEl = document.getElementById('mini-modal-message');
    const inputWrap = document.getElementById('mini-modal-input-wrap');
    const inputEl = document.getElementById('mini-modal-input');
    const cancelBtn = document.getElementById('mini-modal-cancel-btn');
    const confirmBtn = document.getElementById('mini-modal-confirm-btn');

    if (!backdrop) {
      console.warn("Mini modal backdrop not found in DOM, message:", message);
      if (showInput) {
        resolve(inputValue || null);
      } else {
        resolve(true);
      }
      return;
    }

    if (titleEl) titleEl.innerText = title;
    if (msgEl) msgEl.innerText = message;

    let iconSvg = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><line x1="12" y1="16" x2="12" y2="12"></line><line x1="12" y1="8" x2="12.01" y2="8"></line></svg>';
    if (type === 'warning') {
      iconSvg = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#f59e0b" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"></path><line x1="12" y1="9" x2="12" y2="13"></line><line x1="12" y1="17" x2="12.01" y2="17"></line></svg>';
    } else if (type === 'error') {
      iconSvg = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#ef4444" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"></circle><line x1="15" y1="9" x2="9" y2="15"></line><line x1="9" y1="9" x2="15" y2="15"></line></svg>';
    } else if (type === 'success') {
      iconSvg = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#10b981" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 11.08V12a10 10 0 1 1-5.93-9.14"></path><polyline points="22 4 12 14.01 9 11.01"></polyline></svg>';
    } else if (type === 'prompt' || showInput) {
      iconSvg = '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"></path><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z"></path></svg>';
    }
    if (iconEl) iconEl.innerHTML = iconSvg;

    if (showInput) {
      if (inputWrap) inputWrap.style.display = 'block';
      if (inputEl) {
        inputEl.value = inputValue || '';
        inputEl.placeholder = inputPlaceholder || '';
      }
    } else {
      if (inputWrap) inputWrap.style.display = 'none';
    }

    if (cancelBtn) {
      if (cancelText) {
        cancelBtn.style.display = 'inline-block';
        cancelBtn.innerText = cancelText;
      } else {
        cancelBtn.style.display = 'none';
      }
    }

    if (confirmBtn) {
      confirmBtn.innerText = confirmText || 'OK';
      confirmBtn.className = 'btn btn-primary mini-modal-btn';
    }

    backdrop.style.display = 'flex';
    document.body.classList.add('modal-open');

    if (showInput && inputEl) {
      setTimeout(() => {
        inputEl.focus();
        inputEl.select();
      }, 50);

      inputEl.onkeydown = (e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          _onMiniModalConfirm();
        } else if (e.key === 'Escape') {
          e.preventDefault();
          _onMiniModalCancel();
        }
      };
    }
  });
}

function _closeMiniModal() {
  const backdrop = document.getElementById('mini-modal-backdrop');
  if (backdrop) backdrop.style.display = 'none';
  const otherModals = document.querySelectorAll('.modal-backdrop:not(#mini-modal-backdrop)');
  let hasOpenOther = false;
  otherModals.forEach(m => {
    if (m.style.display !== 'none' && m.style.display !== '') hasOpenOther = true;
  });
  if (!hasOpenOther) {
    document.body.classList.remove('modal-open');
  }
}

function _onMiniModalConfirm() {
  const inputWrap = document.getElementById('mini-modal-input-wrap');
  const inputEl = document.getElementById('mini-modal-input');
  const isInput = inputWrap && inputWrap.style.display !== 'none';
  const val = isInput && inputEl ? inputEl.value : true;
  _closeMiniModal();
  if (_miniModalResolver) {
    const res = _miniModalResolver;
    _miniModalResolver = null;
    res(val);
  }
}

function _onMiniModalCancel() {
  _closeMiniModal();
  if (_miniModalResolver) {
    const res = _miniModalResolver;
    _miniModalResolver = null;
    res(null);
  }
}

function _onMiniModalBackdropClick() {
  _onMiniModalCancel();
}

function initMiniModalHandlers() {
  if (typeof document === 'undefined') return;
  const backdrop = document.getElementById('mini-modal-backdrop');
  if (backdrop && !backdrop.dataset.miniModalBound) {
    backdrop.dataset.miniModalBound = '1';
    backdrop.addEventListener('click', (e) => {
      if (e.target === backdrop) _onMiniModalBackdropClick();
    });
  }
  const cancelBtn = document.getElementById('mini-modal-cancel-btn');
  if (cancelBtn && !cancelBtn.dataset.miniModalBound) {
    cancelBtn.dataset.miniModalBound = '1';
    cancelBtn.addEventListener('click', () => _onMiniModalCancel());
  }
  const confirmBtn = document.getElementById('mini-modal-confirm-btn');
  if (confirmBtn && !confirmBtn.dataset.miniModalBound) {
    confirmBtn.dataset.miniModalBound = '1';
    confirmBtn.addEventListener('click', () => _onMiniModalConfirm());
  }
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', initMiniModalHandlers);
  } else {
    initMiniModalHandlers();
  }
}

function showMiniAlert(message, title = 'Notice', type = 'info') {
  return showMiniModal({
    title,
    message: String(message),
    type,
    confirmText: 'OK',
    cancelText: null,
  });
}

function showMiniConfirm(message, title = 'Confirmation', type = 'warning', confirmText = 'Confirm', cancelText = 'Cancel') {
  return showMiniModal({
    title,
    message: String(message),
    type,
    confirmText,
    cancelText,
  });
}

function showMiniPrompt(message, defaultValue = '', title = 'Input Required', placeholder = '') {
  return showMiniModal({
    title,
    message: String(message),
    type: 'prompt',
    showInput: true,
    inputValue: defaultValue,
    inputPlaceholder: placeholder,
    confirmText: 'Confirm',
    cancelText: 'Cancel',
  });
}

// Global window overrides replacing native blocking dialogs
window.showMiniModal = showMiniModal;
window.showMiniAlert = showMiniAlert;
window.showMiniConfirm = showMiniConfirm;
window.showMiniPrompt = showMiniPrompt;
window._onMiniModalConfirm = _onMiniModalConfirm;
window._onMiniModalCancel = _onMiniModalCancel;
window._onMiniModalBackdropClick = _onMiniModalBackdropClick;

// Override native window dialogs
window.alert = function(msg) {
  return showMiniAlert(msg, 'Notice', 'info');
};

window.prompt = function(msg, def) {
  return showMiniPrompt(msg, def || '', 'Input Required', '');
};

window.confirm = function(msg) {
  return showMiniConfirm(msg, 'Confirmation', 'warning');
};

let _toastTimer = null;
function showToast(msg, type = 'success') {
  const toast = document.getElementById('toast-msg');
  if (!toast) return;
  if (_toastTimer) clearTimeout(_toastTimer);
  toast.innerText = msg;
  toast.classList.remove('error', 'warning', 'info');
  if (type === 'error') {
    toast.classList.add('error');
  } else if (type === 'warning') {
    toast.classList.add('warning');
  } else if (type === 'info') {
    toast.classList.add('info');
  }
  toast.classList.add('show');
  const duration = (type === 'error' || type === 'warning') ? 4500 : 2800;
  _toastTimer = setTimeout(() => {
    toast.classList.remove('show');
    toast.classList.remove('error', 'warning', 'info');
  }, duration);
}

