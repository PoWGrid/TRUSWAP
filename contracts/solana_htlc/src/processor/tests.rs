//! Unit tests for Solana HTLC processor and state packing.

use crate::raw::{self, Pubkey};
use crate::state::{SwapState, SwapStatus};
use super::Processor;

#[test]
fn test_compute_hash160_deterministic() {
    let secret = [0x42u8; 32];
    let h1 = Processor::compute_hash160(&secret);
    let h2 = Processor::compute_hash160(&secret);
    assert_eq!(h1, h2);
    let expected = [
        0x87, 0x39, 0xf4, 0x0e, 0xc4, 0xdb, 0xf5, 0x69, 0xdc, 0xb3,
        0x81, 0x34, 0xc6, 0xe7, 0x31, 0x09, 0x08, 0x56, 0x69, 0x81,
    ];
    assert_eq!(h1, expected);
}

#[test]
fn test_swap_state_pack_unpack_roundtrip() {
    let original = SwapState {
        is_initialized: true,
        status: SwapStatus::Active,
        swap_id: [7u8; 32],
        sender: Pubkey::new_unique(),
        receiver: Pubkey::new_unique(),
        mint: Pubkey::new_unique(),
        escrow_token_account: Pubkey::new_unique(),
        amount: 50_000_000,
        hash160: [9u8; 20],
        timelock: 1770000000,
        secret: [0u8; 32],
        bump: 254,
    };

    let mut buf = [0u8; SwapState::LEN];
    SwapState::pack(original, &mut buf).unwrap();

    let unpacked = SwapState::unpack(&buf).unwrap();
    assert_eq!(original, unpacked);
}

#[test]
fn test_corrupted_status_byte_rejected() {
    let mut buf = [0u8; SwapState::LEN];
    buf[0] = 1;
    buf[1] = 5; // Invalid SwapStatus discriminant (> 4)
    assert!(SwapState::unpack(&buf).is_err());
}

#[test]
fn test_corrupted_bool_byte_rejected() {
    let mut buf = [0u8; SwapState::LEN];
    buf[0] = 2; // Invalid bool discriminant (> 1)
    buf[1] = 1;
    assert!(SwapState::unpack(&buf).is_err());
}

#[test]
fn test_instruction_pack_unpack_all() {
    use crate::instruction::HtlcInstruction;
    let (swap_id, secret, hash160) = ([0x55u8; 32], [0x77u8; 32], [0x33u8; 20]);
    let cases = [
        HtlcInstruction::InitSwap { swap_id, hash160, amount: 10_000_000, timelock: 1780000000 },
        HtlcInstruction::ClaimSwap { swap_id, secret },
        HtlcInstruction::RefundSwap { swap_id },
        HtlcInstruction::CooperativeRefund { swap_id },
        HtlcInstruction::WithdrawPending { swap_id },
    ];
    for ix in cases {
        assert_eq!(HtlcInstruction::unpack(&ix.pack()).unwrap(), ix);
    }
}

#[test]
fn test_instruction_trailing_and_short_bytes_rejected() {
    use crate::instruction::HtlcInstruction;
    let mut packed = HtlcInstruction::RefundSwap { swap_id: [0x55u8; 32] }.pack();
    packed.push(0xff);
    assert!(HtlcInstruction::unpack(&packed).is_err());
    packed.truncate(packed.len() - 2);
    assert!(HtlcInstruction::unpack(&packed).is_err());
}

#[test]
fn test_log_secret_formatting() {
    use super::crypto::hex_nibble;
    assert_eq!((hex_nibble(0), hex_nibble(9), hex_nibble(10), hex_nibble(15)), (b'0', b'9', b'a', b'f'));
    Processor::log_secret(&[0xabu8; 32]);
}

#[test]
fn test_swap_state_write_init_and_borrow_roundtrip() {
    let (mut buf, swap_id, hash160) = ([0xeeu8; SwapState::LEN], [0x12u8; 32], [0x34u8; 20]);
    let (s, r, m, e) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
    SwapState::write_init(&mut buf, &swap_id, &s, &r, &m, &e, 123_456, &hash160, 1_770_000_000, 251).unwrap();
    let borrowed = SwapState::borrow(&buf).unwrap();
    assert!(borrowed.is_initialized() && borrowed.status == SwapStatus::Active && borrowed.secret == [0u8; 32]);
    assert_eq!(*borrowed, SwapState::unpack(&buf).unwrap());
    let bm = SwapState::borrow_mut(&mut buf).unwrap();
    bm.status = SwapStatus::PendingWithdrawal;
    bm.secret = [0x55u8; 32];
    let b2 = SwapState::borrow(&buf).unwrap();
    assert_eq!((b2.status, b2.secret), (SwapStatus::PendingWithdrawal, [0x55u8; 32]));
}

#[test]
fn test_raw_deserialize_with_dup_account() {
    use core::mem::MaybeUninit;
    let (key0, owner0, prog_id) = ([0x11u8; 32], [0x22u8; 32], [0x33u8; 32]);
    let mut big = std::vec![0u8; 11000];
    big[0..8].copy_from_slice(&2u64.to_le_bytes());
    big[8..11].copy_from_slice(&[0xff, 1, 1]);
    big[16..48].copy_from_slice(&key0);
    big[48..80].copy_from_slice(&owner0);
    big[80..88].copy_from_slice(&777u64.to_le_bytes());
    let mut pos = ((96 + 10240 + 7) & !7) + 16; // +8 rent_epoch, +8 dup account 0
    big[pos..pos + 8].copy_from_slice(&3u64.to_le_bytes());
    pos += 8;
    big[pos..pos + 3].copy_from_slice(&[9, 8, 7]);
    big[pos + 3..pos + 35].copy_from_slice(&prog_id);

    let mut storage = MaybeUninit::<[raw::Account; raw::MAX_ACCOUNTS]>::uninit();
    let buf_ref = unsafe { &mut *(storage.as_mut_ptr() as *mut [MaybeUninit<raw::Account>; raw::MAX_ACCOUNTS]) };
    let (pid, accs, ix) = unsafe { raw::deserialize(big.as_mut_ptr(), buf_ref).unwrap() };
    assert_eq!((pid.0, accs.len(), accs[0].key().0, accs[1].key().0, accs[1].lamports(), ix), (prog_id, 2, key0, key0, 777, &[9u8, 8, 7][..]));
}

struct HostAcc { key: Pubkey, owner: Pubkey, lamports: u64, data: std::vec::Vec<u8>, data_len_raw: u64 }
impl HostAcc {
    fn new(key: Pubkey, owner: Pubkey, lamports: u64, data: std::vec::Vec<u8>) -> Self {
        let data_len_raw = data.len() as u64;
        Self { key, owner, lamports, data, data_len_raw }
    }
    fn acc(&mut self, is_signer: bool, is_writable: bool) -> raw::Account {
        raw::Account {
            key: &self.key, is_signer, is_writable, lamports: &mut self.lamports,
            data_ptr: self.data.as_mut_ptr(), data_len_ptr: &mut self.data_len_raw,
            data_len: core::cell::Cell::new(self.data.len()), owner: &self.owner, rent_epoch: 0,
        }
    }
}
fn tok_data(mint: &Pubkey, owner: &Pubkey, amount: u64, st: u8) -> std::vec::Vec<u8> {
    let mut d = std::vec![0u8; 165];
    d[0..32].copy_from_slice(&mint.0);
    d[32..64].copy_from_slice(&owner.0);
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = st;
    d
}
fn clock_data(ts: i64) -> std::vec::Vec<u8> {
    let mut d = std::vec![0u8; 40];
    d[32..40].copy_from_slice(&ts.to_le_bytes());
    d
}

#[test]
fn test_processor_all_five_instructions() {
    use crate::error::HtlcError;
    use crate::instruction::HtlcInstruction;

    let pid = Pubkey::new_unique();
    let tok_prog = Pubkey::new_unique();
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let mint = Pubkey::new_unique();
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let secret = [0x99u8; 32];
    let hash160 = Processor::compute_hash160(&secret);

    // 1. Init -> Frozen Claim -> WithdrawPending
    let swap1 = [0x44u8; 32];
    let (pda1_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap1], &pid).unwrap();
    let mut a_sender = HostAcc::new(sender, sys_prog, 10_000_000, std::vec![]);
    let mut a_receiver = HostAcc::new(receiver, sys_prog, 0, std::vec![]);
    let s_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda1_key, &tok_prog, &mint).unwrap();
    let r_ata = raw::derive_associated_token_address(&receiver, &tok_prog, &mint).unwrap();
    let mut a_s_tok = HostAcc::new(s_ata, tok_prog, 1, tok_data(&mint, &sender, 1_000_000, 1));
    let mut a_esc1 = HostAcc::new(esc_ata, tok_prog, 1, tok_data(&mint, &pda1_key, 0, 1));
    let mut a_pda1 = HostAcc::new(pda1_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    let mut a_mint = HostAcc::new(mint, tok_prog, 1, std::vec![0u8; 82]);
    let mut a_tp = HostAcc::new(tok_prog, sys_prog, 1, std::vec![]);
    let mut a_sp = HostAcc::new(sys_prog, sys_prog, 1, std::vec![]);
    let mut a_clk = HostAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, clock_data(1_000_000));
    let mut a_r_tok = HostAcc::new(r_ata, tok_prog, 1, tok_data(&mint, &receiver, 0, 2));

    let init1 = HtlcInstruction::InitSwap { swap_id: swap1, hash160, amount: 500_000, timelock: 1_003_600 }.pack();
    Processor::process(&pid, &[
        a_sender.acc(true, true), a_receiver.acc(false, false), a_s_tok.acc(false, true),
        a_esc1.acc(false, true), a_pda1.acc(false, true), a_mint.acc(false, false),
        a_tp.acc(false, false), a_sp.acc(false, false), a_clk.acc(false, false),
    ], &init1).unwrap();
    assert_eq!(SwapState::borrow(&a_pda1.data).unwrap().status, SwapStatus::Active);

    let claim1 = HtlcInstruction::ClaimSwap { swap_id: swap1, secret }.pack();
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, false), a_esc1.acc(false, true),
        a_pda1.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false),
    ], &claim1).unwrap();
    assert_eq!(SwapState::borrow(&a_pda1.data).unwrap().status, SwapStatus::PendingWithdrawal);

    let wd = HtlcInstruction::WithdrawPending { swap_id: swap1 }.pack();
    assert_eq!(Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda1.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
    ], &wd), Err(HtlcError::AccountFrozen));
    a_r_tok.data[108] = 1;
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda1.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
    ], &wd).unwrap();
    assert_eq!(a_pda1.lamports, 0);

    // 2. Non-frozen direct ClaimSwap
    let mut a_pda2 = HostAcc::new(pda1_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    SwapState::write_init(&mut a_pda2.data, &swap1, &sender, &receiver, &mint, &a_esc1.key, 500_000, &hash160, 1_003_600, 254).unwrap();
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda2.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false), a_sender.acc(false, true),
    ], &claim1).unwrap();
    assert_eq!(a_pda2.lamports, 0);

    // 3. RefundSwap (timelock guard -> expired success) and CooperativeRefund
    let mut a_pda3 = HostAcc::new(pda1_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    SwapState::write_init(&mut a_pda3.data, &swap1, &sender, &receiver, &mint, &a_esc1.key, 500_000, &hash160, 1_003_600, 254).unwrap();
    let ref_ix = HtlcInstruction::RefundSwap { swap_id: swap1 }.pack();
    assert_eq!(Processor::process(&pid, &[
        a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda3.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false),
    ], &ref_ix), Err(HtlcError::TimelockNotExpired));
    a_clk.data = clock_data(1_003_600);
    Processor::process(&pid, &[
        a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda3.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false),
    ], &ref_ix).unwrap();
    assert_eq!(a_pda3.lamports, 0);

    let mut a_pda4 = HostAcc::new(pda1_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    SwapState::write_init(&mut a_pda4.data, &swap1, &sender, &receiver, &mint, &a_esc1.key, 500_000, &hash160, 1_003_600, 254).unwrap();
    let coop_ix = HtlcInstruction::CooperativeRefund { swap_id: swap1 }.pack();
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_s_tok.acc(false, true), a_esc1.acc(false, true),
        a_pda4.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
    ], &coop_ix).unwrap();
    assert_eq!(a_pda4.lamports, 0);
}

#[test]
fn test_usdc_mint_constants() {
    assert_eq!(raw::USDC_MINT_MAINNET.to_bytes()[0], 198);
    assert_eq!(raw::USDC_MINT_DEVNET.to_bytes()[0], 59);
}

#[test]
fn test_swap_pda_rent_constant() {
    use super::init::SWAP_PDA_RENT_LAMPORTS;
    let expected_rent = (128 + SwapState::LEN as u64) * 6960;
    assert_eq!(SWAP_PDA_RENT_LAMPORTS, expected_rent);
    assert_eq!(SWAP_PDA_RENT_LAMPORTS, 2_498_640);
}

