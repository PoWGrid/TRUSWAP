// --- Transaction Details Inspector & Renderer ---

function renderTxDetailContent(data) {
  const detailBox = document.getElementById('explorer-detail-box');
  if (!detailBox) return;

  const isConfirmed = !!data.is_confirmed;
  const confs = data.confirmations !== undefined ? data.confirmations : (isConfirmed ? 1 : 0);
  const blockHeight = data.block_height !== null && data.block_height !== undefined ? data.block_height : 'Pending in Mempool';
  const blockHash = data.block_hash || '—';

  const inputs = Array.isArray(data.inputs) ? data.inputs : [];
  const outputs = Array.isArray(data.outputs) ? data.outputs : [];
  const totalOutTru = (typeof data.total_out_tru === 'number' && !Number.isNaN(data.total_out_tru) && data.total_out_tru > 0)
    ? data.total_out_tru
    : outputs.reduce((sum, out) => sum + (out.amount_tru !== undefined ? Number(out.amount_tru) : (Number(out.amount_atoms) || 0) / 100000000), 0);
  const sizeBytes = (typeof data.size_bytes === 'number' && data.size_bytes > 0)
    ? data.size_bytes
    : (10 + inputs.reduce((sum, inp) => sum + 41 + Math.round((inp.script_sig ? inp.script_sig.length : 214) / 2), 0)
      + outputs.reduce((sum, out) => sum + 9 + Math.round((out.script_pubkey ? out.script_pubkey.length : 50) / 2), 0));
  const isQuantumTx = !!data.is_quantum
    || outputs.some(o => o.is_quantum || (o.address && o.address.startsWith('truq1:')) || (o.script_pubkey && (o.script_pubkey.includes('bb51') || o.script_pubkey.includes('bb'))))
    || inputs.some(i => i.is_quantum || (i.script_sig && i.script_sig.length >= 2000));
  const isEvolve = isEvolveTx(data);
  const evolveOutput = outputs.find(o => {
    const spk = (o.script_pubkey || '').toLowerCase();
    return spk.includes('5452555f45564f4c5645') || spk.includes('5452555f544f4b454e5f45564f4c5645');
  });
  const evolvePayload = evolveOutput ? parseEvolvePayload(evolveOutput.script_pubkey) : null;

  const inputsHtml = inputs.length > 0 ? inputs.map((inp, idx) => {
    const isCb = inp.is_coinbase || (inp.prev_txid && (inp.prev_txid.toLowerCase().includes('genesis') || inp.prev_txid.split('').every(c => c === '0')));
    const prevTx = inp.prev_txid || '0000000000000000000000000000000000000000000000000000000000000000';
    const shortPrev = prevTx.length > 18 ? `${prevTx.slice(0, 8)}...${prevTx.slice(-6)}` : prevTx;
    const isWotsSig = inp.is_quantum || (inp.script_sig && inp.script_sig.length >= 2000);
    const sigLenBytes = inp.script_sig ? Math.round(inp.script_sig.length / 2) : 0;
    return `
      <div class="tru-tx-io-item">
        <div class="tru-tx-target-group">
          ${isCb ? `<span style="color: #fbbf24; font-weight: 700;">Coinbase</span>` : `
            <span class="tru-tx-target-link" data-inspect-tx="${escapeHtml(prevTx)}" title="View Prevout: ${escapeHtml(prevTx)}">${escapeHtml(shortPrev)}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(prevTx)}" title="Copy Prevout TXID">Copy</button>
          `}
          ${isWotsSig ? `<span class="mini-tag-quantum" style="background: rgba(168, 85, 247, 0.2); color: #c084fc; border: 1px solid rgba(168, 85, 247, 0.4); border-radius: 4px; padding: 1px 6px; font-size: 0.65rem; font-weight: 700;">WOTS+ Signature (${sigLenBytes} B)</span>` : ''}
        </div>
        <div class="tru-tx-io-sub">
          ${isCb ? 'Mint' : `Output #${inp.prev_vout !== undefined ? inp.prev_vout : idx}`}
        </div>
      </div>
    `;
  }).join('') : `<div class="tru-tx-io-item" style="justify-content: center; color: #64748b;">No inputs recorded</div>`;

  const outputsHtml = outputs.length > 0 ? outputs.map(out => {
    const isQuantum = out.is_quantum || (out.address && out.address.startsWith('truq1:')) || (out.script_pubkey && out.script_pubkey.includes('bb51'));
    const isOutEvolveAnchor = (out.script_pubkey && ((out.script_pubkey.toLowerCase().includes('5452555f45564f4c5645') || out.script_pubkey.toLowerCase().includes('5452555f544f4b454e5f45564f4c5645')))) || (isEvolve && (out.amount_atoms === 0 || out.amount_tru === 0));
    const isCarrierReturn = isEvolve && !isOutEvolveAnchor && (out.amount_atoms > 0 || out.amount_tru > 0);

    const target = out.display_target || out.address || `${data.txid}:${out.vout}`;
    let shortTarget = target;
    if (isOutEvolveAnchor) {
      shortTarget = 'TRU EVOLVE Commitment';
    } else if (out.address && out.address.startsWith('truq1:')) {
      const parts = out.address.split(':');
      const scriptPart = parts[1] || '';
      shortTarget = scriptPart.length > 14 ? `truq1:${scriptPart.slice(0, 8)}...${scriptPart.slice(-6)}` : out.address;
    } else if (target.length > 20) {
      shortTarget = `${target.slice(0, 10)}...${target.slice(-8)}`;
    }

    return `
      <div class="tru-tx-io-item">
        <div class="tru-tx-target-group">
          ${isOutEvolveAnchor ? `
            <span style="color: #c084fc; font-weight: 700; font-family: var(--font-mono); font-size: 0.8rem; display: inline-flex; align-items: center; gap: 4px;">
              ${escapeHtml(shortTarget)}
            </span>
          ` : `
            <span class="tru-tx-target-link" data-inspect-address="${escapeHtml(target)}" title="View Address: ${escapeHtml(target)}">${escapeHtml(shortTarget)}</span>
            <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem;" data-copy-text="${escapeHtml(target)}" title="Copy Address">Copy</button>
          `}
          ${isQuantum ? '<span class="mini-tag-quantum" style="background: rgba(168, 85, 247, 0.2); color: #c084fc; border: 1px solid rgba(168, 85, 247, 0.4); border-radius: 4px; padding: 1px 6px; font-size: 0.65rem; font-weight: 700;">WOTS+ (Quantum Safe)</span>' : ''}
          ${isCarrierReturn ? '<span class="mini-tag-htlc" style="background: rgba(56, 189, 248, 0.15); color: #38bdf8; border: 1px solid rgba(56, 189, 248, 0.35); font-size: 0.65rem; font-weight: 700;">Carrier Out</span>' : ''}
        </div>
        <div class="tru-tx-io-sub">
          ${(out.amount_tru !== undefined ? out.amount_tru : (out.amount_atoms || 0) / 100000000).toFixed(4)} TRU
        </div>
      </div>
    `;
  }).join('') : `<div class="tru-tx-io-item" style="justify-content: center; color: #64748b;">No outputs recorded</div>`;

  detailBox.innerHTML = `
    <div class="detail-nav-row">
      <button type="button" class="detail-back-btn" data-explorer-action="live-feed">
        ← Back to Live Feeds
      </button>
    </div>

    <!-- Transaction Top Card -->
    <div class="tru-tx-banner-box">
      <div style="display: flex; justify-content: space-between; align-items: center;">
        <span class="tru-tx-banner-label">Transaction Hash (TXID)</span>
        <button type="button" class="mecha-mini-btn" data-copy-text="${escapeHtml(data.txid)}">
          Copy TXID
        </button>
      </div>
      <div class="tru-tx-hash-row">
        <span class="tru-tx-hash-val">${escapeHtml(data.txid)}</span>
      </div>
      <div class="tru-tx-badges-row">
        <span class="badge-confs ${isConfirmed ? '' : 'pending'}">
          ${isConfirmed ? `● ${confs} CONFIRMATIONS` : '○ PENDING (MEMPOOL)'}
        </span>
        ${isQuantumTx ? `<span class="badge-confs" style="background: rgba(168, 85, 247, 0.15); color: #c084fc; border-color: rgba(168, 85, 247, 0.4); font-weight: 800;">QUANTUM-RESISTANT (WOTS+)</span>` : ''}
        ${isEvolve ? `<span class="badge-confs" style="background: linear-gradient(135deg, rgba(168, 85, 247, 0.25), rgba(192, 132, 252, 0.15)); color: #d8b4fe; border-color: rgba(168, 85, 247, 0.5); font-weight: 800;">AI EVOLVE COMMITMENT</span>` : ''}
        <span class="take-modal-pill-badge" style="color: var(--accent-cyan);">
          Block Height: ${typeof blockHeight === 'number' ? `#${blockHeight}` : blockHeight}
        </span>
        <span class="take-modal-pill-badge" style="color: #cbd5e1;">
          Fee: ${(data.fee_tru !== undefined && data.fee_tru !== null && !Number.isNaN(Number(data.fee_tru)) ? Number(data.fee_tru) : 0.0001).toFixed(4)} TRU
        </span>
      </div>
    </div>

    <!-- Flow Diagram (Inputs / Outputs) -->
    <div class="tru-tx-flow-grid">
      <div class="tru-tx-flow-col">
        <div class="tru-tx-flow-header">
          <span>Inputs (${inputs.length})</span>
          <span>From</span>
        </div>
        ${inputsHtml}
      </div>
      <div class="tru-tx-flow-col">
        <div class="tru-tx-flow-header">
          <span>Outputs (${outputs.length})</span>
          <span style="color: var(--accent-cyan); font-weight: 700;">${totalOutTru.toFixed(4)} TRU Total</span>
        </div>
        ${outputsHtml}
      </div>
    </div>

    ${isEvolve && evolvePayload ? `
    <!-- TRU-EVOLVE Protocol Verification Panel -->
    <div class="tru-tx-meta-box" style="border-color: rgba(168, 85, 247, 0.45); background: linear-gradient(180deg, rgba(22, 16, 38, 0.8) 0%, rgba(13, 16, 23, 0.9) 100%);">
      <div class="tru-tx-meta-title" style="color: #d8b4fe; display: flex; align-items: center; justify-content: space-between;">
        <span style="display: flex; align-items: center; gap: 6px;">
          TRU-EVOLVE Neural Token State Commitment
        </span>
        <span style="font-size: 0.72rem; color: #a855f7; font-family: var(--font-mono); font-weight: 600;">OP_RETURN PROTOCOL ANCHOR</span>
      </div>
      <div class="tru-tx-meta-grid" style="margin-top: 10px;">
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Protocol:</span>
          <span class="tru-tx-meta-val" style="color: #c084fc; font-weight: 700;">${escapeHtml(evolvePayload.protocol)}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Token Symbol:</span>
          <span class="tru-tx-meta-val highlight-gold">${escapeHtml(evolvePayload.symbol)}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Token ID:</span>
          <span class="tru-tx-meta-val" style="color: var(--accent-cyan);">${escapeHtml(evolvePayload.tokenId)}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Evolution Epoch:</span>
          <span class="tru-tx-meta-val">Epoch #${escapeHtml(evolvePayload.epoch)}</span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Engine / Checkpoint:</span>
          <span class="tru-tx-meta-val" style="font-size: 0.76rem;">${escapeHtml(evolvePayload.engine)}</span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">State Transition:</span>
          <span class="tru-tx-meta-val" style="font-size: 0.72rem; word-break: break-all; color: #94a3b8;">
            ${evolvePayload.prevHash ? `<span style="color: #cbd5e1;">Prev: ${escapeHtml(evolvePayload.prevHash)}</span><br>` : ''}
            <span style="color: #a855f7; font-weight: 700;">Committed State Hash: ${escapeHtml(evolvePayload.newHash || '—')}</span>
          </span>
        </div>
      </div>
    </div>
    ` : ''}

    <!-- Metadata Grid -->
    <div class="tru-tx-meta-box">
      <div class="tru-tx-meta-title">Technical Specifications & Block Attachment</div>
      <div class="tru-tx-meta-grid">
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Size:</span>
          <span class="tru-tx-meta-val">${sizeBytes} bytes</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Locktime:</span>
          <span class="tru-tx-meta-val">${data.locktime !== undefined ? data.locktime : (data.lock_time || 0)}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Version:</span>
          <span class="tru-tx-meta-val">${data.version || 1}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Is Coinbase:</span>
          <span class="tru-tx-meta-val">${data.is_coinbase ? 'Yes' : 'No'}</span>
        </div>
        <div class="tru-tx-meta-row">
          <span class="tru-tx-meta-label">Block Hash:</span>
          <span class="tru-tx-meta-val" title="${escapeHtml(blockHash)}">
            ${blockHash && blockHash !== '—' ? `
              <button type="button" data-inspect-block="${escapeHtml(blockHash)}" style="background: none; border: none; padding: 0; font: inherit; color: #60a5fa; text-decoration: underline; cursor: pointer;">${escapeHtml(blockHash.slice(0, 14))}...${escapeHtml(blockHash.slice(-8))}</button>
              <button type="button" class="mecha-mini-btn" style="height: 18px; padding: 0 4px; font-size: 0.65rem; margin-left: 4px;" data-copy-text="${escapeHtml(blockHash)}">Copy</button>
            ` : '—'}
          </span>
        </div>
        <div class="tru-tx-meta-row full-width">
          <span class="tru-tx-meta-label">Timestamp:</span>
          <span class="tru-tx-meta-val">${escapeHtml(data.formatted_time || 'Recent')}${data.timestamp ? ` <span style="white-space: nowrap; color: #94a3b8; font-size: 0.74rem;">(<span class="live-time-ago" data-timestamp="${data.timestamp}">${timeAgo(data.timestamp)}</span>)</span>` : ''}</span>
        </div>
        ${isQuantumTx ? `
        <div class="tru-tx-meta-row full-width" style="background: rgba(168, 85, 247, 0.08); border: 1px solid rgba(168, 85, 247, 0.25); border-radius: 8px; padding: 12px 14px; margin-top: 6px;">
          <div style="display: flex; flex-direction: column; gap: 6px; width: 100%;">
            <div style="display: flex; justify-content: space-between; align-items: center;">
              <span style="color: #c084fc; font-weight: 700; font-size: 0.82rem; display: flex; align-items: center; gap: 6px;">
                WOTS+ Verification Active (RFC 8391)
              </span>
              <span style="font-size: 0.7rem; color: #a855f7; background: rgba(168, 85, 247, 0.2); padding: 2px 7px; border-radius: 4px; font-family: monospace;">OP_CHECKWOTSVERIFY (0xbb)</span>
            </div>
            <div style="font-size: 0.76rem; color: #cbd5e1; line-height: 1.45;">
              This transaction is protected by post-quantum Winternitz One-Time Signatures (WOTS+) executed directly on the TRU virtual machine via opcode <code>0xbb</code>. Keys and descriptors use the <code>truq1:</code> canonical format, resilient against Shor's algorithm on quantum computers.
            </div>
          </div>
        </div>
        ` : ''}
      </div>
    </div>
  `;
}

