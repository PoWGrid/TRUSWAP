use crate::tru_p2p::scanner::header::parse_tru_block_header;
use crate::tru_p2p::scanner::consensus::{
    compute_block_work_256, compute_chain_work_256, validate_expected_bits, U256,
};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

async fn resolve_header_pair(
    scanner: &BlockScanner,
    verified: &[BlockProto],
    verified_cutoff: u32,
    extra: &[BlockProto],
    h: u32,
) -> (Option<(u32, u32)>, Option<(u32, u32)>) {
    let find_slice = |qh: u32| -> Option<(u32, u32)> {
        extra
            .iter()
            .rev()
            .find(|b| b.height == qh)
            .and_then(|b| parse_tru_block_header(&b.header))
            .map(|hdr| (hdr.timestamp, hdr.bits))
            .or_else(|| {
                (qh <= verified_cutoff).then(|| {
                    verified
                        .iter()
                        .rev()
                        .find(|b| b.height == qh)
                        .and_then(|b| parse_tru_block_header(&b.header))
                        .map(|hdr| (hdr.timestamp, hdr.bits))
                })?
            })
    };
    let need_start = h > 60 && h.is_multiple_of(60);
    let mut parent = (h > 1).then(|| find_slice(h - 1)).flatten();
    let mut start = need_start.then(|| find_slice(h - 60)).flatten();
    if (h > 1 && parent.is_none()) || (need_start && start.is_none()) {
        let cache = scanner.block_cache.read().await;
        if parent.is_none() && h > 1 && h - 1 <= verified_cutoff {
            parent = cache.get(&(h - 1)).map(|c| (c.timestamp as u32, c.bits));
        }
        if start.is_none() && need_start && h - 60 <= verified_cutoff {
            start = cache.get(&(h - 60)).map(|c| (c.timestamp as u32, c.bits));
        }
    }
    (parent, start)
}

pub(crate) async fn verify_chain_block_bits(
    scanner: &BlockScanner,
    verified: &[BlockProto],
    verified_cutoff: u32,
    extra: &[BlockProto],
    height: u32,
    bits: u32,
) -> Result<(), String> {
    let (parent, start) =
        resolve_header_pair(scanner, verified, verified_cutoff, extra, height).await;
    validate_expected_bits(height, bits, |qh| {
        if height > 1 && qh == height - 1 {
            parent
        } else if height > 60 && qh == height - 60 {
            start
        } else {
            None
        }
    })
}

pub(crate) async fn evaluate_fork_work(
    scanner: &BlockScanner,
    all_verified: &[BlockProto],
    chain_asc: &[BlockProto],
    anc_h: u64,
    cur_verified: u64,
) -> Option<U256> {
    for (idx, blk) in chain_asc.iter().enumerate() {
        let hdr = parse_tru_block_header(&blk.header)?;
        if verify_chain_block_bits(
            scanner,
            all_verified,
            anc_h as u32,
            &chain_asc[..idx],
            blk.height,
            hdr.bits,
        )
        .await
        .is_err()
        {
            return None;
        }
    }
    let fork_work = compute_chain_work_256(chain_asc)?;
    let mut replaced_work = U256::ZERO;
    let mut missing = false;
    let cache = scanner.block_cache.read().await;
    for rh in (anc_h + 1)..=cur_verified {
        let bits_opt = all_verified
            .iter()
            .rev()
            .find(|b| b.height as u64 == rh)
            .and_then(|b| parse_tru_block_header(&b.header).map(|h| h.bits))
            .or_else(|| cache.get(&(rh as u32)).map(|c| c.bits));
        let Some(w) = bits_opt.and_then(compute_block_work_256) else {
            missing = true;
            break;
        };
        replaced_work = replaced_work.checked_add(w)?;
    }
    (!missing && fork_work > replaced_work).then_some(fork_work)
}
