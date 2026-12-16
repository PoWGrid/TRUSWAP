// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

interface IERC20 {
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
    function balanceOf(address account) external view returns (uint256);
}

interface IBaseHTLC {
    struct SwapOrder {
        address sender;             // Party who locked the funds (funder) [20 bytes]
        uint64 timelock;            // Unix timestamp expiration [8 bytes]
        bool claimed;               // Set to true once claimed [1 byte]
        bool refunded;              // Set to true once refunded [1 byte]
        address beneficiary;        // Party entitled to claim funds [20 bytes]
        uint96 amount;              // Amount locked in USDC atoms (6 decimals) [12B]
        bytes20 hash160Digest;      // 20-byte ripemd160(sha256(secret)) matching TRU-SWAP-V1
        bytes32 secret;             // Revealed preimage once claimed (0 until claimed)
    }

    event SwapCreated(
        bytes32 indexed swapId,
        address indexed sender,
        address indexed beneficiary,
        address token,
        uint256 amount,
        bytes20 hash160Digest,
        uint256 timelock
    );

    event SwapClaimed(
        bytes32 indexed swapId,
        bytes secret,
        address indexed claimer
    );

    event SwapRefunded(
        bytes32 indexed swapId,
        address indexed refunder
    );

    event WithdrawalPending(
        bytes32 indexed swapId,
        address indexed recipient,
        uint256 amount
    );

    event WithdrawalClaimed(
        address indexed recipient,
        uint256 amount
    );

    function createSwap(
        address beneficiary,
        address token,
        uint256 amount,
        bytes20 hash160Digest,
        uint256 timelock,
        bytes32 salt
    ) external returns (bytes32 swapId);

    function claim(bytes32 swapId, bytes calldata secret) external;
    function refund(bytes32 swapId) external;
    function cooperativeRefund(bytes32 swapId) external;
    function withdrawPending() external;

    function getSwap(bytes32 swapId) external view returns (
        address sender,
        address beneficiary,
        address token,
        uint256 amount,
        bytes20 hash160Digest,
        uint256 timelock,
        bool claimed,
        bool refunded,
        bytes memory secret
    );

    function swaps(bytes32 swapId) external view returns (
        address sender,
        address beneficiary,
        address token,
        uint256 amount,
        bytes20 hash160Digest,
        uint256 timelock,
        bool claimed,
        bool refunded,
        bytes memory secret
    );
}

