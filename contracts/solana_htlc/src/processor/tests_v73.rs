//! Regression tests for v73 PDA owner, writability, and seed verification ordering.

use crate::error::HtlcError;
use crate::instruction::HtlcInstruction;
use crate::raw::{self, Account, Pubkey};
use crate::state::SwapState;
use super::Processor;

struct MockAcc {
    key: Pubkey,
    owner: Pubkey,
    lamports: u64,
    data: [u8; SwapState::LEN],
    data_len_raw: u64,
}

impl MockAcc {
    fn new(key: Pubkey, owner: Pubkey) -> Self {
        Self {
            key,
            owner,
            lamports: 1_000_000,
            data: [0u8; SwapState::LEN], // All-zero uninitialized buffer triggers NotActive if unpacked early
            data_len_raw: SwapState::LEN as u64,
        }
    }

    fn as_account(&mut self, is_signer: bool, is_writable: bool) -> Account {
        Account {
            key: &self.key as *const Pubkey,
            is_signer,
            is_writable,
            lamports: &mut self.lamports as *mut u64,
            data_ptr: self.data.as_mut_ptr(),
            data_len_ptr: &mut self.data_len_raw as *mut u64,
            data_len: core::cell::Cell::new(SwapState::LEN),
            owner: &self.owner as *const Pubkey,
            rent_epoch: 0,
        }
    }
}

#[test]
fn test_post_init_instructions_verify_pda_owner_and_writability_before_unpack() {
    let program_id = Pubkey::new_from_array([0xaa; 32]);
    let swap_id = [0x11u8; 32];
    let secret = [0x22u8; 32];
    let (valid_pda, _) =
        raw::try_find_program_address(&[b"htlc_swap", &swap_id], &program_id).unwrap();
    let wrong_pda = Pubkey::new_from_array([0x09; 32]);
    let foreign_owner = Pubkey::new_from_array([0xbb; 32]);

    let cases: [(&str, [u8; 65], usize); 4] = [
        ("claim", {
            let mut b = [0u8; 65];
            let p = HtlcInstruction::ClaimSwap { swap_id, secret }.pack();
            b[..p.len()].copy_from_slice(&p);
            b
        }, 65),
        ("refund", {
            let mut b = [0u8; 65];
            let p = HtlcInstruction::RefundSwap { swap_id }.pack();
            b[..p.len()].copy_from_slice(&p);
            b
        }, 33),
        ("coop_refund", {
            let mut b = [0u8; 65];
            let p = HtlcInstruction::CooperativeRefund { swap_id }.pack();
            b[..p.len()].copy_from_slice(&p);
            b
        }, 33),
        ("withdraw_pending", {
            let mut b = [0u8; 65];
            let p = HtlcInstruction::WithdrawPending { swap_id }.pack();
            b[..p.len()].copy_from_slice(&p);
            b
        }, 33),
    ];

    for (name, ix_buf, ix_len) in cases {
        let ix = &ix_buf[..ix_len];

        // 1. Read-only swap PDA must fail with InvalidAccountData BEFORE SwapState::unpack (NotActive)
        let mut a0 = MockAcc::new(Pubkey::new_unique(), program_id);
        let mut a1 = MockAcc::new(Pubkey::new_unique(), program_id);
        let mut a2 = MockAcc::new(Pubkey::new_unique(), program_id);
        let mut a3 = MockAcc::new(valid_pda, program_id);
        let mut a4 = MockAcc::new(Pubkey::new_unique(), program_id);
        let mut a5 = MockAcc::new(Pubkey::new_unique(), program_id);
        let accs = [
            a0.as_account(true, false),
            a1.as_account(false, true),
            a2.as_account(false, true),
            a3.as_account(false, false),
            a4.as_account(false, false),
            a5.as_account(false, false),
        ];
        assert_eq!(
            Processor::process(&program_id, &accs, ix),
            Err(HtlcError::InvalidAccountData),
            "{}: read-only PDA must fail before unpack",
            name
        );

        // 2. Foreign-owned swap PDA must fail with IllegalOwner BEFORE SwapState::unpack
        let mut a3_owner = MockAcc::new(valid_pda, foreign_owner);
        let accs_owner = [
            a0.as_account(true, false),
            a1.as_account(false, true),
            a2.as_account(false, true),
            a3_owner.as_account(false, true),
            a4.as_account(false, false),
            a5.as_account(false, false),
        ];
        assert_eq!(
            Processor::process(&program_id, &accs_owner, ix),
            Err(HtlcError::IllegalOwner),
            "{}: foreign-owned PDA must fail before unpack",
            name
        );

        // 3. Mismatched PDA address must fail with InvalidPda BEFORE SwapState::unpack
        let mut a3_pda = MockAcc::new(wrong_pda, program_id);
        let accs_pda = [
            a0.as_account(true, false),
            a1.as_account(false, true),
            a2.as_account(false, true),
            a3_pda.as_account(false, true),
            a4.as_account(false, false),
            a5.as_account(false, false),
        ];
        assert_eq!(
            Processor::process(&program_id, &accs_pda, ix),
            Err(HtlcError::InvalidPda),
            "{}: wrong PDA key must fail before unpack",
            name
        );
    }
}

struct TestAcc {
    key: Pubkey,
    owner: Pubkey,
    lamports: u64,
    data: std::vec::Vec<u8>,
    data_len_raw: u64,
}

impl TestAcc {
    fn new(key: Pubkey, owner: Pubkey, lamports: u64, data: std::vec::Vec<u8>) -> Self {
        let data_len_raw = data.len() as u64;
        Self {
            key,
            owner,
            lamports,
            data,
            data_len_raw,
        }
    }

    fn acc(&mut self, is_signer: bool, is_writable: bool) -> raw::Account {
        raw::Account {
            key: &self.key,
            is_signer,
            is_writable,
            lamports: &mut self.lamports,
            data_ptr: self.data.as_mut_ptr(),
            data_len_ptr: &mut self.data_len_raw,
            data_len: core::cell::Cell::new(self.data.len()),
            owner: &self.owner,
            rent_epoch: 0,
        }
    }
}

fn spl_token_data(mint: &Pubkey, owner: &Pubkey, amount: u64, status: u8) -> std::vec::Vec<u8> {
    let mut d = std::vec![0u8; 165];
    d[0..32].copy_from_slice(&mint.0);
    d[32..64].copy_from_slice(&owner.0);
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = status;
    d
}

fn sysvar_clock_data(unix_ts: i64) -> std::vec::Vec<u8> {
    let mut d = std::vec![0u8; 40];
    d[32..40].copy_from_slice(&unix_ts.to_le_bytes());
    d
}

#[test]
fn test_init_swap_parameter_and_timelock_boundaries() {
    let pid = Pubkey::new_unique();
    let tok_prog = Pubkey::new_unique();
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let mint = Pubkey::new_unique();
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let secret = [0x11u8; 32];
    let hash160 = Processor::compute_hash160(&secret);
    let swap_id = [0x22u8; 32];
    let (pda_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap_id], &pid).unwrap();
    let now = 1_750_000_000i64;

    let s_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda_key, &tok_prog, &mint).unwrap();
    let mut a_sender = TestAcc::new(sender, sys_prog, 10_000_000, std::vec![]);
    let mut a_receiver = TestAcc::new(receiver, sys_prog, 0, std::vec![]);
    let mut a_s_tok = TestAcc::new(s_ata, tok_prog, 1, spl_token_data(&mint, &sender, 1_000_000, 1));
    let mut a_esc = TestAcc::new(esc_ata, tok_prog, 1, spl_token_data(&mint, &pda_key, 0, 1));
    let mut a_pda = TestAcc::new(pda_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    let mut a_mint = TestAcc::new(mint, tok_prog, 1, std::vec![0u8; 82]);
    let mut a_tp = TestAcc::new(tok_prog, sys_prog, 1, std::vec![]);
    let mut a_sp = TestAcc::new(sys_prog, sys_prog, 1, std::vec![]);
    let mut a_clk = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(now));

    let make_accs = |s: &mut TestAcc,
                     r: &mut TestAcc,
                     st: &mut TestAcc,
                     es: &mut TestAcc,
                     pda: &mut TestAcc,
                     m: &mut TestAcc,
                     tp: &mut TestAcc,
                     sp: &mut TestAcc,
                     clk: &mut TestAcc| {
        [
            s.acc(true, true),
            r.acc(false, false),
            st.acc(false, true),
            es.acc(false, true),
            pda.acc(false, true),
            m.acc(false, false),
            tp.acc(false, false),
            sp.acc(false, false),
            clk.acc(false, false),
        ]
    };

    // Zero amount rejected
    let zero_amt = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 0,
        timelock: now + 900,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &zero_amt),
        Err(HtlcError::ZeroAmount)
    );

    // Zero swap_id rejected
    let zero_id = HtlcInstruction::InitSwap {
        swap_id: [0u8; 32],
        hash160,
        amount: 1_000,
        timelock: now + 900,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &zero_id),
        Err(HtlcError::InvalidInstruction)
    );

    // Zero hashlock rejected
    let zero_hash = HtlcInstruction::InitSwap {
        swap_id,
        hash160: [0u8; 20],
        amount: 1_000,
        timelock: now + 900,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &zero_hash),
        Err(HtlcError::ZeroHashlock)
    );

    // Self swap (sender == receiver) and program-as-receiver rejected
    let valid_ix = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 1_000,
        timelock: now + 900,
    }.pack();
    let mut a_self_recv = TestAcc::new(sender, sys_prog, 0, std::vec![]);
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_self_recv, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &valid_ix),
        Err(HtlcError::SelfSwapNotAllowed)
    );
    let mut a_prog_recv = TestAcc::new(pid, sys_prog, 0, std::vec![]);
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_prog_recv, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &valid_ix),
        Err(HtlcError::SelfSwapNotAllowed)
    );

    // Timelock < now + 900 rejected
    let too_short = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 1_000,
        timelock: now + 899,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &too_short),
        Err(HtlcError::TimelockTooShort)
    );

    // Timelock > now + 604_800 rejected
    let too_far = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 1_000,
        timelock: now + 604_801,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &too_far),
        Err(HtlcError::TimelockTooFar)
    );

    // Exact upper boundary (now + 604_800) succeeds
    let max_valid = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 1_000,
        timelock: now + 604_800,
    }.pack();
    Processor::process(&pid, &make_accs(&mut a_sender, &mut a_receiver, &mut a_s_tok, &mut a_esc, &mut a_pda, &mut a_mint, &mut a_tp, &mut a_sp, &mut a_clk), &max_valid).unwrap();
    assert_eq!(SwapState::borrow(&a_pda.data).unwrap().status, crate::state::SwapStatus::Active);
}

#[test]
fn test_claim_refund_coop_and_withdraw_adversarial_guards() {
    let pid = Pubkey::new_unique();
    let tok_prog = Pubkey::new_unique();
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let mint = Pubkey::new_unique();
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let attacker = Pubkey::new_unique();
    let secret = [0x77u8; 32];
    let wrong_secret = [0x78u8; 32];
    let hash160 = Processor::compute_hash160(&secret);
    let swap_id = [0x55u8; 32];
    let timelock = 1_750_005_000i64;
    let (pda_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap_id], &pid).unwrap();

    let mut a_sender = TestAcc::new(sender, sys_prog, 10_000_000, std::vec![]);
    let mut a_receiver = TestAcc::new(receiver, sys_prog, 0, std::vec![]);
    let mut a_attacker = TestAcc::new(attacker, sys_prog, 0, std::vec![]);
    let s_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();
    let r_ata = raw::derive_associated_token_address(&receiver, &tok_prog, &mint).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda_key, &tok_prog, &mint).unwrap();
    let mut a_s_tok = TestAcc::new(s_ata, tok_prog, 1, spl_token_data(&mint, &sender, 0, 1));
    let mut a_r_tok = TestAcc::new(r_ata, tok_prog, 1, spl_token_data(&mint, &receiver, 0, 1));
    let mut a_att_tok = TestAcc::new(Pubkey::new_unique(), tok_prog, 1, spl_token_data(&mint, &attacker, 0, 1));
    let mut a_esc = TestAcc::new(esc_ata, tok_prog, 1, spl_token_data(&mint, &pda_key, 500_000, 1));
    let esc_key = a_esc.key;
    let mut a_tp = TestAcc::new(tok_prog, sys_prog, 1, std::vec![]);

    let make_active_pda = || {
        let mut pda = TestAcc::new(pda_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
        SwapState::write_init(&mut pda.data, &swap_id, &sender, &receiver, &mint, &esc_key, 500_000, &hash160, timelock, 254).unwrap();
        pda
    };

    // 1. ClaimSwap boundary: clock == timelock fails (strictly now < timelock required)
    let mut a_pda = make_active_pda();
    let mut a_clk_exact = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(timelock));
    let claim_ok = HtlcInstruction::ClaimSwap { swap_id, secret }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_exact.acc(false, false), a_sender.acc(false, true),
        ], &claim_ok),
        Err(HtlcError::TimelockExpired)
    );

    // 2. ClaimSwap with wrong secret fails at timelock - 1
    let mut a_clk_before = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(timelock - 1));
    let claim_wrong = HtlcInstruction::ClaimSwap { swap_id, secret: wrong_secret }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false), a_sender.acc(false, true),
        ], &claim_wrong),
        Err(HtlcError::InvalidSecret)
    );

    // 3. Destination ATA must strictly belong to state.receiver (even with valid secret);
    //    and permissionless settlement with valid secret closes only into state.receiver's ATA.
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_att_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false), a_sender.acc(false, true),
        ], &claim_ok),
        Err(HtlcError::InvalidTokenOwner)
    );
    let mut a_pda_relayed = make_active_pda();
    Processor::process(&pid, &[
        a_attacker.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
        a_pda_relayed.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false), a_sender.acc(false, true),
    ], &claim_ok).unwrap();
    assert_eq!(a_pda_relayed.lamports, 0);

    // 4. RefundSwap fails by attacker and fails at timelock - 1, and CooperativeRefund fails by sender
    let refund_ix = HtlcInstruction::RefundSwap { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false),
        ], &refund_ix),
        Err(HtlcError::TimelockNotExpired)
    );
    assert_eq!(
        Processor::process(&pid, &[
            a_attacker.acc(true, false), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_exact.acc(false, false),
        ], &refund_ix),
        Err(HtlcError::InvalidAuthority)
    );
    let coop_ix = HtlcInstruction::CooperativeRefund { swap_id }.pack();
    assert!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false),
        ], &coop_ix).is_err(),
        "Sender must not trigger CooperativeRefund"
    );

    // 5. WithdrawPending fails while Active and transitions cleanly only after frozen claim
    let wd_ix = HtlcInstruction::WithdrawPending { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &wd_ix),
        Err(HtlcError::NoPendingWithdrawal)
    );

    // Transition Active -> PendingWithdrawal via frozen receiver token account
    a_r_tok.data[108] = 2; // Frozen
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, false), a_esc.acc(false, true),
        a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false),
    ], &claim_ok).unwrap();
    let st_pending = SwapState::borrow(&a_pda.data).unwrap();
    assert_eq!(st_pending.status, crate::state::SwapStatus::PendingWithdrawal);
    assert_eq!(st_pending.secret, secret);

    // Double claim / late refund while PendingWithdrawal must fail with NotActive
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, false), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false),
        ], &claim_ok),
        Err(HtlcError::NotActive)
    );
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_exact.acc(false, false),
        ], &refund_ix),
        Err(HtlcError::NotActive)
    );

    // Non-receiver cannot WithdrawPending
    a_r_tok.data[108] = 1; // Unfrozen
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &wd_ix),
        Err(HtlcError::InvalidAuthority)
    );

    // Once claimed/settled, PDA is closed (lamports=0, data=0) and further ClaimSwap fails cleanly
    Processor::process(&pid, &[
        a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
        a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
    ], &wd_ix).unwrap();
    assert_eq!(a_pda.lamports, 0);
    assert!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_before.acc(false, false), a_sender.acc(false, true),
        ], &claim_ok).is_err()
    );
}

#[test]
fn test_prefunded_escrow_ata_allowed_and_frozen_sender_refund_pending_withdraw() {
    let pid = Pubkey::new_unique();
    let tok_prog = Pubkey::new_unique();
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let mint = Pubkey::new_unique();
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let secret = [0x31u8; 32];
    let hash160 = Processor::compute_hash160(&secret);
    let swap_id = [0x61u8; 32];
    let now = 1_750_000_000i64;
    let timelock = now + 900;
    let (pda_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap_id], &pid).unwrap();

    let s_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda_key, &tok_prog, &mint).unwrap();
    let mut a_sender = TestAcc::new(sender, sys_prog, 10_000_000, std::vec![]);
    let mut a_receiver = TestAcc::new(receiver, sys_prog, 0, std::vec![]);
    let mut a_s_tok = TestAcc::new(s_ata, tok_prog, 1, spl_token_data(&mint, &sender, 1_000_000, 1));
    // Griefer sent 1 atomic USDC to escrow ATA beforehand — InitSwap must succeed!
    let mut a_esc = TestAcc::new(esc_ata, tok_prog, 1, spl_token_data(&mint, &pda_key, 1, 1));
    let mut a_pda = TestAcc::new(pda_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    let mut a_mint = TestAcc::new(mint, tok_prog, 1, std::vec![0u8; 82]);
    let mut a_tp = TestAcc::new(tok_prog, sys_prog, 1, std::vec![]);
    let mut a_sp = TestAcc::new(sys_prog, sys_prog, 1, std::vec![]);
    let mut a_clk_exp = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(timelock));

    // Reject zero/system receiver
    let mut a_zero_recv = TestAcc::new(sys_prog, sys_prog, 0, std::vec![]);
    let init_ix = HtlcInstruction::InitSwap { swap_id, hash160, amount: 500_000, timelock }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_zero_recv.acc(false, false), a_s_tok.acc(false, true),
            a_esc.acc(false, true), a_pda.acc(false, true), a_mint.acc(false, false),
            a_tp.acc(false, false), a_sp.acc(false, false), a_clk_exp.acc(false, false),
        ], &HtlcInstruction::InitSwap { swap_id, hash160, amount: 500_000, timelock: now + 900 }.pack()),
        Err(HtlcError::InvalidAccountData)
    );

    // Pre-funded escrow ATA succeeds with valid clock
    let mut a_clk_init = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(now));
    Processor::process(&pid, &[
        a_sender.acc(true, true), a_receiver.acc(false, false), a_s_tok.acc(false, true),
        a_esc.acc(false, true), a_pda.acc(false, true), a_mint.acc(false, false),
        a_tp.acc(false, false), a_sp.acc(false, false), a_clk_init.acc(false, false),
    ], &init_ix).unwrap();

    // Freeze sender ATA -> expired RefundSwap parks safely in PendingWithdrawal (secret stays [0; 32])
    a_s_tok.data[108] = 2;
    let refund_ix = HtlcInstruction::RefundSwap { swap_id }.pack();
    Processor::process(&pid, &[
        a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
        a_pda.acc(false, true), a_tp.acc(false, false), a_clk_exp.acc(false, false),
    ], &refund_ix).unwrap();
    let st = SwapState::borrow(&a_pda.data).unwrap();
    assert_eq!(st.status, crate::state::SwapStatus::PendingWithdrawal);
    assert_eq!(st.secret, [0u8; 32]);

    // Receiver must NOT steal a pending refund via WithdrawPending
    let mut a_r_tok = TestAcc::new(Pubkey::new_unique(), tok_prog, 1, spl_token_data(&mint, &receiver, 0, 1));
    let wd_ix = HtlcInstruction::WithdrawPending { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &wd_ix),
        Err(HtlcError::InvalidAuthority)
    );

    // Unfreeze sender ATA -> sender completes WithdrawPending cleanly
    a_s_tok.data[108] = 1;
    Processor::process(&pid, &[
        a_sender.acc(true, true), a_s_tok.acc(false, true), a_esc.acc(false, true),
        a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
    ], &wd_ix).unwrap();
    assert_eq!(a_pda.lamports, 0);

    // Devnet USDC mint gated behind feature = "devnet"
    assert!(super::helpers::is_supported_mint_strict(&raw::USDC_MINT_MAINNET));
    assert_eq!(super::helpers::is_supported_mint_strict(&raw::USDC_MINT_DEVNET), cfg!(feature = "devnet"));
}

#[test]
fn test_canonical_ata_zero_secret_and_coop_pending_guards() {
    let pid = Pubkey::new_unique();
    let tok_prog = Pubkey::new_unique();
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let mint = Pubkey::new_unique();
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let secret = [0x44u8; 32];
    let hash160 = Processor::compute_hash160(&secret);
    let swap_id = [0x88u8; 32];
    let now = 1_750_000_000i64;
    let timelock = now + 1800;
    let (pda_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap_id], &pid).unwrap();

    assert_eq!(Processor::compute_hash160(&[0u8; 32]), raw::HASH160_ZERO_SECRET);

    let s_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();
    let r_ata = raw::derive_associated_token_address(&receiver, &tok_prog, &mint).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda_key, &tok_prog, &mint).unwrap();

    let mut a_sender = TestAcc::new(sender, sys_prog, 10_000_000, std::vec![]);
    let mut a_receiver = TestAcc::new(receiver, sys_prog, 0, std::vec![]);
    let mut a_s_tok = TestAcc::new(s_ata, tok_prog, 1, spl_token_data(&mint, &sender, 1_000_000, 1));
    let mut a_r_tok = TestAcc::new(r_ata, tok_prog, 1, spl_token_data(&mint, &receiver, 0, 1));
    let mut a_esc = TestAcc::new(esc_ata, tok_prog, 1, spl_token_data(&mint, &pda_key, 500_000, 1));
    let mut a_esc_fake = TestAcc::new(Pubkey::new_unique(), tok_prog, 1, spl_token_data(&mint, &pda_key, 0, 1));
    let mut a_s_tok_fake = TestAcc::new(Pubkey::new_unique(), tok_prog, 1, spl_token_data(&mint, &sender, 0, 1));
    let mut a_r_tok_fake = TestAcc::new(Pubkey::new_unique(), tok_prog, 1, spl_token_data(&mint, &receiver, 0, 1));
    let mut a_pda = TestAcc::new(pda_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    let mut a_mint = TestAcc::new(mint, tok_prog, 1, std::vec![0u8; 82]);
    let mut a_tp = TestAcc::new(tok_prog, sys_prog, 1, std::vec![]);
    let mut a_sp = TestAcc::new(sys_prog, sys_prog, 1, std::vec![]);
    let mut a_clk = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(now));
    let mut a_clk_exp = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(timelock));

    // 1. InitSwap rejects HASH160([0u8; 32])
    let zero_secret_init = HtlcInstruction::InitSwap {
        swap_id,
        hash160: raw::HASH160_ZERO_SECRET,
        amount: 500_000,
        timelock,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_receiver.acc(false, false), a_s_tok.acc(false, true),
            a_esc.acc(false, true), a_pda.acc(false, true), a_mint.acc(false, false),
            a_tp.acc(false, false), a_sp.acc(false, false), a_clk.acc(false, false),
        ], &zero_secret_init),
        Err(HtlcError::ZeroHashlock)
    );

    // 2. InitSwap rejects non-canonical escrow token account (even when owned by swap_pda)
    let valid_init = HtlcInstruction::InitSwap {
        swap_id,
        hash160,
        amount: 500_000,
        timelock,
    }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_receiver.acc(false, false), a_s_tok.acc(false, true),
            a_esc_fake.acc(false, true), a_pda.acc(false, true), a_mint.acc(false, false),
            a_tp.acc(false, false), a_sp.acc(false, false), a_clk.acc(false, false),
        ], &valid_init),
        Err(HtlcError::InvalidPda)
    );

    // Prepare active SwapState
    SwapState::write_init(&mut a_pda.data, &swap_id, &sender, &receiver, &mint, &esc_ata, 500_000, &hash160, timelock, 254).unwrap();

    // 3. ClaimSwap rejects all-zero secret even if hash160 was overwritten to HASH160_ZERO_SECRET
    {
        let mut pda_zero = TestAcc::new(pda_key, pid, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
        SwapState::write_init(&mut pda_zero.data, &swap_id, &sender, &receiver, &mint, &esc_ata, 500_000, &raw::HASH160_ZERO_SECRET, timelock, 254).unwrap();
        let zero_claim = HtlcInstruction::ClaimSwap { swap_id, secret: [0u8; 32] }.pack();
        assert_eq!(
            Processor::process(&pid, &[
                a_receiver.acc(true, false), a_r_tok.acc(false, true), a_esc.acc(false, true),
                pda_zero.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false), a_sender.acc(false, true),
            ], &zero_claim),
            Err(HtlcError::InvalidSecret)
        );
    }

    // 4. ClaimSwap, RefundSwap, CooperativeRefund reject non-canonical destination ATA
    let claim_ix = HtlcInstruction::ClaimSwap { swap_id, secret }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok_fake.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk.acc(false, false), a_sender.acc(false, true),
        ], &claim_ix),
        Err(HtlcError::InvalidPda)
    );
    let refund_ix = HtlcInstruction::RefundSwap { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_sender.acc(true, true), a_s_tok_fake.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_clk_exp.acc(false, false),
        ], &refund_ix),
        Err(HtlcError::InvalidPda)
    );
    let coop_ix = HtlcInstruction::CooperativeRefund { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_s_tok_fake.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &coop_ix),
        Err(HtlcError::InvalidPda)
    );

    // 5. WithdrawPending rejects non-canonical destination ATA and CooperativeRefund rejects PendingWithdrawal
    let bm = SwapState::borrow_mut(&mut a_pda.data).unwrap();
    bm.status = crate::state::SwapStatus::PendingWithdrawal;
    bm.secret = secret;
    let wd_ix = HtlcInstruction::WithdrawPending { swap_id }.pack();
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_r_tok_fake.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &wd_ix),
        Err(HtlcError::InvalidPda)
    );
    assert_eq!(
        Processor::process(&pid, &[
            a_receiver.acc(true, false), a_s_tok.acc(false, true), a_esc.acc(false, true),
            a_pda.acc(false, true), a_tp.acc(false, false), a_sender.acc(false, true),
        ], &coop_ix),
        Err(HtlcError::NotActive)
    );
}

#[test]
fn test_init_swap_prefunded_system_pda_sets_data_len_and_initializes() {
    let pid = Pubkey::new_unique();
    let tok_prog = raw::SPL_TOKEN_PROGRAM_ID;
    let sys_prog = raw::SYSTEM_PROGRAM_ID;
    let sender = Pubkey::new_unique();
    let receiver = Pubkey::new_unique();
    let mint = raw::USDC_MINT_MAINNET;
    let swap_id = [0x64u8; 32];
    let secret = [0x65u8; 32];
    let hash160 = Processor::compute_hash160(&secret);
    let now: i64 = 1_750_000_000;
    let timelock: i64 = now + 7200;

    let (pda_key, _) = raw::try_find_program_address(&[b"htlc_swap", &swap_id], &pid).unwrap();
    let esc_ata = raw::derive_associated_token_address(&pda_key, &tok_prog, &mint).unwrap();
    let sender_ata = raw::derive_associated_token_address(&sender, &tok_prog, &mint).unwrap();

    let mut a_sender = TestAcc::new(sender, sys_prog, 5_000_000, std::vec![]);
    let mut a_receiver = TestAcc::new(receiver, sys_prog, 0, std::vec![]);
    let mut a_s_tok = TestAcc::new(sender_ata, tok_prog, 1, spl_token_data(&mint, &sender, 1_000_000, 1));
    let mut a_esc = TestAcc::new(esc_ata, tok_prog, 1, spl_token_data(&mint, &pda_key, 0, 1));
    // Pre-funded System-owned PDA simulating dust-lamport griefing (owner = SystemProgram, len = 0 backed by SwapState buffer)
    let mut a_pda = TestAcc::new(pda_key, sys_prog, super::init::SWAP_PDA_RENT_LAMPORTS, std::vec![0u8; SwapState::LEN]);
    let mut a_mint = TestAcc::new(mint, tok_prog, 1, std::vec![0u8; 82]);
    let mut a_tp = TestAcc::new(tok_prog, sys_prog, 1, std::vec![]);
    let mut a_sp = TestAcc::new(sys_prog, sys_prog, 1, std::vec![]);
    let mut a_clk = TestAcc::new(raw::SYSVAR_CLOCK_ID, raw::SYSVAR_PROGRAM_ID, 1, sysvar_clock_data(now));

    let pda_acc = a_pda.acc(false, true);
    pda_acc.set_data_len(0);
    assert_eq!(pda_acc.data_len(), 0);

    let init_ix = HtlcInstruction::InitSwap { swap_id, amount: 500_000, hash160, timelock }.pack();
    let res = Processor::process(&pid, &[
        a_sender.acc(true, true), a_receiver.acc(false, false), a_s_tok.acc(false, true),
        a_esc.acc(false, true), pda_acc, a_mint.acc(false, false),
        a_tp.acc(false, false), a_sp.acc(false, false), a_clk.acc(false, false),
    ], &init_ix);
    assert_eq!(res, Ok(()));
    assert_eq!(a_pda.data[0], 1);
    let st = SwapState::unpack(&a_pda.data).unwrap();
    assert_eq!(st.swap_id, swap_id);
    let amount = st.amount;
    assert_eq!(amount, 500_000);
    assert_eq!(st.hash160, hash160);
}


