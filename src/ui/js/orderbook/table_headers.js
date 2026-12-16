function updateTableHeaders(filter) {
  const tr = document.getElementById('orderbook-headers');
  const colgroup = document.getElementById('orderbook-colgroup');
  const table = document.getElementById('orderbook-table');
  if (!tr) return;

  if (filter === 'mempool') {
    if (table) table.style.minWidth = '660px';
    if (colgroup) {
      colgroup.innerHTML = `
        <col style="width: 110px;">
        <col style="width: 80px;">
        <col style="width: 90px;">
        <col style="width: 80px;">
        <col style="width: 80px;">
        <col style="width: 70px;">
        <col style="width: 85px;">
        <col style="width: 95px;">
      `;
    }
    tr.innerHTML = `
      <th style="text-align: left; padding-left: 10px;">Type</th>
      <th>Channel</th>
      <th style="text-align: right;">Amount</th>
      <th>Outputs</th>
      <th>Inputs</th>
      <th>Age</th>
      <th>TXID</th>
      <th>Status</th>
    `;
  } else if (filter === 'inprogress') {
    if (table) table.style.minWidth = '580px';
    if (colgroup) {
      colgroup.innerHTML = `
        <col style="width: 70px;">
        <col style="width: 170px;">
        <col style="width: 95px;">
        <col style="width: 95px;">
        <col style="width: 75px;">
        <col style="width: 75px;">
      `;
    }
    tr.innerHTML = `
      <th style="text-align: left; padding-left: 10px;">Side</th>
      <th>Network Confirmations</th>
      <th style="text-align: right;">Amount (TRU)</th>
      <th style="text-align: right;">Total (USDC)</th>
      <th>Expires</th>
      <th style="text-align: center;">Action</th>
    `;
  } else if (filter === 'history' || filter === 'ledger') {
    if (table) table.style.minWidth = '100%';
    if (colgroup) {
      colgroup.innerHTML = `
        <col style="width: 120px;">
        <col style="width: 65px;">
        <col style="width: 85px;">
        <col style="width: 85px;">
        <col style="width: 85px;">
        <col style="width: 95px;">
        <col style="width: 95px;">
      `;
    }
    tr.innerHTML = `
      <th style="text-align: left; padding-left: 10px;">Block / Time</th>
      <th>Side</th>
      <th style="text-align: right;">Price (USDC)</th>
      <th style="text-align: right;">Amount (TRU)</th>
      <th style="text-align: right;">Total (USDC)</th>
      <th>Settlement</th>
      <th>Claim TXID</th>
    `;
  } else {
    // book, asks, bids
    if (table) table.style.minWidth = '100%';
    if (colgroup) {
      colgroup.innerHTML = `
        <col style="width: 34%;">
        <col style="width: 22%;">
        <col style="width: 22%;">
        <col style="width: 22%;">
      `;
    }
    tr.innerHTML = `
      <th style="text-align: left; padding-left: 10px;">Price (USDC)</th>
      <th style="text-align: right;">Amount (TRU)</th>
      <th style="text-align: right;">Total (USDC)</th>
      <th style="text-align: center;">Action</th>
    `;
  }
}

