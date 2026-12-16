@echo off
title TRUSWAP v1.3.0 - P2P Cross-Chain Atomic Swap Runner
cd /d "%~dp0"
echo ======================================================================
echo   TRUSWAP v1.3.0 (Windows x64) - Cross-Chain P2P Atomic Swaps
echo   TRU (Proof-of-Work) ^<--^> Base (Ethereum L2 USDC) ^& Solana (SPL USDC)
echo ======================================================================
echo.
if exist "truswap.exe" (
    truswap.exe %*
) else if exist "target\release\truswap.exe" (
    target\release\truswap.exe %*
) else (
    cargo run --release -- %*
)
if errorlevel 1 pause
