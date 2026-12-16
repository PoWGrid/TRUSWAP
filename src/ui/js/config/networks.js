// --- Centralized Network, Contracts & Explorers Configuration ---
// Single source of truth for all cross-chain contracts, SBF programs, RPCs, and explorers.

var TRUSWAP_NETWORKS = {
  base_mainnet: {
    chainId: 8453,
    name: "Base",
    explorerUrl: "https://basescan.org",
    htlcContract: "0x4D493a165A1d002a521BD1FC77c4088C785Daf8e",
    usdcContract: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
    rpcUrl: "https://mainnet.base.org",
    wssUrl: "wss://mainnet.base.org"
  },
  base_sepolia: {
    chainId: 84532,
    name: "Base Sepolia",
    explorerUrl: "https://sepolia.basescan.org",
    htlcContract: "0xdEfC528f26aD607ed65CcF24149CA72FA074b6a4",
    usdcContract: "0x036CbD53842c5426634e7929541eC2318f3dCF7e",
    rpcUrl: "https://sepolia.base.org",
    wssUrl: "wss://sepolia.base.org"
  },
  solana_mainnet: {
    chainId: 101,
    name: "Solana",
    explorerUrl: "https://explorer.solana.com",
    htlcProgramId: "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt",
    usdcMint: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
    rpcUrl: "https://api.mainnet-beta.solana.com"
  },
  solana_devnet: {
    chainId: 103,
    name: "Solana Devnet",
    explorerUrl: "https://explorer.solana.com/?cluster=devnet",
    htlcProgramId: "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt",
    usdcMint: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU",
    rpcUrl: "https://api.devnet.solana.com"
  }
};

var ACTIVE_NETWORK = {
  isTestnet: false,
  baseChainId: TRUSWAP_NETWORKS.base_mainnet.chainId,
  baseNetworkName: TRUSWAP_NETWORKS.base_mainnet.name,
  baseExplorerUrl: TRUSWAP_NETWORKS.base_mainnet.explorerUrl,
  baseHtlcAddress: TRUSWAP_NETWORKS.base_mainnet.htlcContract,
  baseUsdcAddress: TRUSWAP_NETWORKS.base_mainnet.usdcContract,
  solanaNetworkName: TRUSWAP_NETWORKS.solana_mainnet.name,
  solanaExplorerUrl: TRUSWAP_NETWORKS.solana_mainnet.explorerUrl,
  solanaHtlcProgramId: TRUSWAP_NETWORKS.solana_mainnet.htlcProgramId,
  solanaUsdcMint: TRUSWAP_NETWORKS.solana_mainnet.usdcMint
};

function getActiveHtlcAddress(isSolana) {
  return isSolana ? ACTIVE_NETWORK.solanaHtlcProgramId : ACTIVE_NETWORK.baseHtlcAddress;
}

function getActiveUsdcAddress(isSolana) {
  return isSolana ? ACTIVE_NETWORK.solanaUsdcMint : ACTIVE_NETWORK.baseUsdcAddress;
}

function getActiveExplorerUrl(isSolana) {
  return isSolana ? ACTIVE_NETWORK.solanaExplorerUrl : ACTIVE_NETWORK.baseExplorerUrl;
}

function getExplorerAddressUrl(isSolana, address) {
  if (!address) return '';
  const clean = String(address).trim();
  if (isSolana) {
    const cluster = ACTIVE_NETWORK.isTestnet ? '?cluster=devnet' : '';
    return `https://explorer.solana.com/address/${clean}${cluster}`;
  }
  return `${ACTIVE_NETWORK.baseExplorerUrl}/address/${clean}`;
}

function getExplorerTxUrl(isSolana, txHash) {
  if (!txHash) return '';
  const clean = String(txHash).trim();
  if (isSolana) {
    const cluster = ACTIVE_NETWORK.isTestnet ? '?cluster=devnet' : '';
    return `https://explorer.solana.com/tx/${clean}${cluster}`;
  }
  return `${ACTIVE_NETWORK.baseExplorerUrl}/tx/${clean}`;
}

function getExplorerHtlcUrl(isSolana) {
  const addr = getActiveHtlcAddress(isSolana);
  return getExplorerAddressUrl(isSolana, addr);
}

function getExplorerUsdcUrl(isSolana) {
  const mintOrToken = getActiveUsdcAddress(isSolana);
  if (isSolana) {
    const cluster = ACTIVE_NETWORK.isTestnet ? '?cluster=devnet' : '';
    return `https://explorer.solana.com/address/${mintOrToken}${cluster}`;
  }
  return `${ACTIVE_NETWORK.baseExplorerUrl}/token/${mintOrToken}`;
}

function updateNetworksFromVaultStatus(data) {
  if (!data) return;
  const isTestnet = !!data.is_testnet;
  ACTIVE_NETWORK.isTestnet = isTestnet;

  if (data.chain_id) ACTIVE_NETWORK.baseChainId = data.chain_id;
  if (data.network_name) ACTIVE_NETWORK.baseNetworkName = data.network_name;
  if (data.explorer_url) ACTIVE_NETWORK.baseExplorerUrl = data.explorer_url;
  if (data.base_htlc_contract) ACTIVE_NETWORK.baseHtlcAddress = data.base_htlc_contract;
  if (data.base_usdc_contract) ACTIVE_NETWORK.baseUsdcAddress = data.base_usdc_contract;

  ACTIVE_NETWORK.solanaNetworkName = isTestnet ? TRUSWAP_NETWORKS.solana_devnet.name : TRUSWAP_NETWORKS.solana_mainnet.name;
  ACTIVE_NETWORK.solanaExplorerUrl = isTestnet ? TRUSWAP_NETWORKS.solana_devnet.explorerUrl : TRUSWAP_NETWORKS.solana_mainnet.explorerUrl;
  if (data.solana_htlc_program_id) ACTIVE_NETWORK.solanaHtlcProgramId = data.solana_htlc_program_id;
  if (data.solana_usdc_mint) ACTIVE_NETWORK.solanaUsdcMint = data.solana_usdc_mint;

  // Sync legacy globals for backward compatibility
  BASE_CHAIN_ID = ACTIVE_NETWORK.baseChainId;
  BASE_NETWORK_NAME = ACTIVE_NETWORK.baseNetworkName;
  BASE_EXPLORER_URL = ACTIVE_NETWORK.baseExplorerUrl;
  BASE_HTLC_ADDR = ACTIVE_NETWORK.baseHtlcAddress;
  BASE_USDC_ADDR = ACTIVE_NETWORK.baseUsdcAddress;
  IS_TESTNET = ACTIVE_NETWORK.isTestnet;
}

function applyInitialNetworkDefaults() {
  const baseHtlcEl = document.getElementById('explorer-htlc-address');
  if (baseHtlcEl && (baseHtlcEl.innerText === 'Loading...' || baseHtlcEl.innerText.includes('00000000'))) {
    baseHtlcEl.innerText = ACTIVE_NETWORK.baseHtlcAddress;
  }
  const baseUsdcEl = document.getElementById('explorer-usdc-address');
  if (baseUsdcEl && baseUsdcEl.innerText === 'Loading...') {
    baseUsdcEl.innerText = ACTIVE_NETWORK.baseUsdcAddress;
  }
  const solHtlcEl = document.getElementById('explorer-solana-htlc');
  if (solHtlcEl && solHtlcEl.innerText === 'Loading...') {
    solHtlcEl.innerText = ACTIVE_NETWORK.solanaHtlcProgramId;
  }
  const solUsdcEl = document.getElementById('explorer-solana-usdc');
  if (solUsdcEl && solUsdcEl.innerText === 'Loading...') {
    solUsdcEl.innerText = ACTIVE_NETWORK.solanaUsdcMint;
  }
  const linkBaseHtlc = document.getElementById('link-basescan-htlc');
  if (linkBaseHtlc) linkBaseHtlc.href = getExplorerHtlcUrl(false);
  const linkBaseUsdc = document.getElementById('link-basescan-usdc');
  if (linkBaseUsdc) linkBaseUsdc.href = getExplorerUsdcUrl(false);
  const linkSolCard = document.getElementById('link-solana-card-explorer');
  if (linkSolCard) linkSolCard.href = getActiveExplorerUrl(true);
  const linkSolHtlc = document.getElementById('link-solscan-htlc');
  if (linkSolHtlc) linkSolHtlc.href = getExplorerHtlcUrl(true);
  const linkSolUsdc = document.getElementById('link-solscan-usdc');
  if (linkSolUsdc) linkSolUsdc.href = getExplorerUsdcUrl(true);
}

if (typeof document !== 'undefined') {
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', applyInitialNetworkDefaults);
  } else {
    applyInitialNetworkDefaults();
  }
}
