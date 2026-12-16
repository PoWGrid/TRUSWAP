function formatAuditLogLine(raw) {
  if (!raw) return '';
  let escaped = escapeHtml(raw);
  // Highlight timestamp [HH:MM:SS]
  escaped = escaped.replace(/^(\[\d{2}:\d{2}:\d{2}\])/, '<span class="log-ts">$1</span>');
  // Highlight guard and system tags
  escaped = escaped.replace(/(\[[A-Za-z0-9_\s-]+Guard[A-Za-z0-9_\s-]*\]|\[AUTONOMOUS\]|\[ENGINE\]|\[ConfirmationGuard\])/g, '<span class="log-guard">$1</span>');
  // Highlight hex addresses & txids
  escaped = escaped.replace(/(0x[a-fA-F0-9]{8,}|Hash160=[a-fA-F0-9x]+|[a-f0-9]{32,64})/g, '<span class="log-hex">$1</span>');
  return escaped;
}

function renderAutomationConsole() {
  const consoleEl = document.getElementById('audit-modal-console');
  if (!consoleEl) return;

  const relevantLogs = activeAuditModalHash ? getLogsForSwap(activeAuditModalHash) : [];
  if (relevantLogs.length === 0) {
    const cleanH = String(activeAuditModalHash || '').replace(/^0x/, '').toLowerCase();
    const shortH = escapeHtml(cleanH.slice(0, 8));
    consoleEl.innerHTML = `<div style="color: #64748b; font-style: italic; padding: 14px 10px;"> No telemetry events logged yet for swap 0x${shortH}... Waiting for events...</div>`;
    return;
  }

  consoleEl.innerHTML = relevantLogs.map(l => `<div class="audit-log-line ${getLogLineClass(l)}">${formatAuditLogLine(l)}</div>`).join('');

  if (auditAutoScroll) {
    consoleEl.scrollTop = consoleEl.scrollHeight;
  }
}

function copyAutomationLogsToClipboard(event) {
  if (event) {
    if (typeof event.preventDefault === 'function') event.preventDefault();
    if (typeof event.stopPropagation === 'function') event.stopPropagation();
  }

  const relevantLogs = activeAuditModalHash ? getLogsForSwap(activeAuditModalHash) : [];
  let text = (Array.isArray(relevantLogs) && relevantLogs.length > 0)
    ? relevantLogs.filter(Boolean).join('\n')
    : '';

  if (!text) {
    const consoleEl = document.getElementById('audit-modal-console');
    if (consoleEl) {
      text = consoleEl.innerText || consoleEl.textContent || '';
    }
  }

  if (!text || text.includes('No telemetry events logged yet') || text.includes('No daemon events logged yet')) {
    if (typeof showToast === 'function') {
      showToast(' No automation logs available for this swap', 'warning');
    }
    return;
  }

  const btn = event ? (event.currentTarget || event.target) : (document.getElementById('audit-btn-copy') || document.querySelector('.audit-console-tools button:last-child'));
  const originalText = btn ? btn.innerText : 'Copy Logs';

  if (typeof copyToClipboard === 'function') {
    copyToClipboard(text, ' Automation logs copied to clipboard!');
  } else {
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.left = '-9999px';
      ta.style.top = '-9999px';
      ta.setAttribute('readonly', '');
      document.body.appendChild(ta);
      ta.select();
      ta.setSelectionRange(0, 99999);
      const successful = document.execCommand('copy');
      document.body.removeChild(ta);
      if (successful && typeof showToast === 'function') {
        showToast(' Automation logs copied to clipboard!');
      }
    } catch (e) {
      console.error('Copy fallback failed:', e);
    }
  }

  if (btn) {
    btn.innerText = '✓ Copied!';
    btn.style.color = '#10b981';
    btn.style.borderColor = 'rgba(16, 185, 129, 0.6)';
    setTimeout(() => {
      btn.innerText = originalText;
      btn.style.color = '';
      btn.style.borderColor = '';
    }, 1800);
  }
}

function toggleAutoScrollLogs() {
  auditAutoScroll = !auditAutoScroll;
  const btn = document.getElementById('audit-btn-autoscroll');
  if (btn) {
    btn.innerText = `Auto-Scroll: ${auditAutoScroll ? 'ON' : 'OFF'}`;
  }
}

// Adjust button content fit: if content overflows button boundaries, hide icons to keep text/badges fitting cleanly.
// When width increases, remove no-icon so icons reappear seamlessly.
function adjustButtonContentFit() {
  const buttons = document.querySelectorAll('.ob-tab-btn');
  if (!buttons.length) return;

  // Step 1: Remove 'no-icon' to test and measure width with icons present
  buttons.forEach(btn => btn.classList.remove('no-icon'));

  // Step 2: Check each button if its content scrollWidth exceeds its clientWidth
  buttons.forEach(btn => {
    if (btn.clientWidth > 0 && btn.scrollWidth > btn.clientWidth + 1) {
      btn.classList.add('no-icon');
    }
  });
}
window.adjustButtonContentFit = adjustButtonContentFit;

if (typeof window !== 'undefined') {
  window.addEventListener('resize', adjustButtonContentFit);
  window.addEventListener('DOMContentLoaded', () => {
    setTimeout(adjustButtonContentFit, 100);
    const container = document.querySelector('.orderbook-tabs');
    if (container && window.ResizeObserver) {
      new ResizeObserver(() => adjustButtonContentFit()).observe(container);
    }
  });
  if (document.readyState === 'complete' || document.readyState === 'interactive') {
    setTimeout(adjustButtonContentFit, 50);
    const container = document.querySelector('.orderbook-tabs');
    if (container && window.ResizeObserver) {
      new ResizeObserver(() => adjustButtonContentFit()).observe(container);
    }
  }
}

// Global exports
window.handleAutomationLog = handleAutomationLog;
window.handleAutomationLogsList = handleAutomationLogsList;
window.openAutomationAuditModal = openAutomationAuditModal;
window.closeAutomationAuditModal = closeAutomationAuditModal;
window.updateAuditModalTimeline = updateAuditModalTimeline;
window.copyAutomationLogsToClipboard = copyAutomationLogsToClipboard;
window.toggleAutoScrollLogs = toggleAutoScrollLogs;

