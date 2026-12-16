use super::scanner::{
    check_tru_pow, compute_tru_block_hash,
    consensus::validate_expected_bits,
    header::{compute_tru_merkle_root_from_parsed_checked, parse_block_transactions_checked},
    parse_tru_block_header,
    pipeline::verify::{verify_tr09_block_commitment, TRU_TR09_COMMITMENT_HEIGHT},
};
use super::wire::BlockProto;
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::Path;
use tracing::{debug, info, warn};

pub const DEFAULT_CACHE_PATH: &str = "./data/tru.dat";
pub const DEFAULT_VERIFY_TAIL_BLOCKS: usize = 0;

pub type CachedChainData = (Vec<BlockProto>, u64, String);

fn cleanup_orphan_tmp_files(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s == "tru.tmp" || s == "tru.dat.tmp" || s.starts_with("tru.tmp.") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Loads cached blocks from compressed tru.dat, performs cryptographic verification of the tail blocks,
/// and returns the contiguous verified blocks and tip metadata.
pub fn load_cached_chain(
    path: &Path,
    verify_tail_count: usize,
) -> Result<Option<CachedChainData>, Box<dyn std::error::Error + Send + Sync>> {
    if let Some(parent) = path.parent() {
        cleanup_orphan_tmp_files(parent);
    }
    let tmp_path = path.with_extension("tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    if !path.exists() {
        return Ok(None);
    }

    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    let compressed_len = metadata.len();

    let mut magic = [0u8; 8];
    let has_magic = std::io::Read::read_exact(&mut file, &mut magic).is_ok()
        && &magic == super::scanner::chain_batch::CHAIN_BATCH_PB_MAGIC;
    let mut blocks: Vec<BlockProto> = if has_magic {
        let reader = BufReader::new(file);
        super::scanner::chain_batch::read_chain_batch_pb_gzip(reader, 512 * 1024 * 1024)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
    } else {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(0))?;
        let reader = BufReader::new(file);
        let decoder = GzDecoder::new(reader);
        let bounded_reader = std::io::Read::take(decoder, 512 * 1024 * 1024);
        serde_json::from_reader(bounded_reader)?
    };

    if blocks.is_empty() {
        return Ok(None);
    }

    // Sort by height to ensure strict sequential order
    blocks.sort_by_key(|b| b.height);

    // Verify genesis block (#1) hash, height & prev_hash link against pinned Mainnet Genesis
    if let Some(genesis) = blocks.first() {
        let gen_prev = parse_tru_block_header(&genesis.header)
            .map(|h| h.prev_hash)
            .unwrap_or_default();
        if genesis.height != 1
            || gen_prev != "00".repeat(32)
            || !genesis
                .hash
                .eq_ignore_ascii_case(super::scanner::pipeline::verify::TRU_MAINNET_GENESIS_HASH)
        {
            warn!(
                "[TRU-CACHE] Corrupt or forged cache: invalid genesis height #{}, hash={}, prevHash={}",
                genesis.height, genesis.hash, gen_prev
            );
            return Ok(None);
        }
    }

    // Cryptographic verification across ALL cached blocks (header, PoW, prevHash, nBits)
    // plus parallel Merkle validation across tail blocks (or full chain when verify_tail_count == 0).
    let total_blocks = blocks.len();
    let Some(last_block) = blocks.last() else {
        return Ok(None);
    };
    let tail_start = if verify_tail_count == 0 {
        0
    } else {
        total_blocks.saturating_sub(verify_tail_count)
    };
    let start_block = &blocks[tail_start.min(total_blocks - 1)];

    debug!(
        "[TRU-CACHE] Verifying full cache headers (#1..#{}) and Merkle proofs (#{}..#{})...",
        last_block.height,
        start_block.height,
        last_block.height
    );

    let verify_block_payload = |i: usize, blk: &BlockProto, hdr_opt: &Option<super::scanner::TruBlockHeader>| -> bool {
        let need_merkle = i >= tail_start;
        let need_tr09 = blk.height >= TRU_TR09_COMMITMENT_HEIGHT;
        if !need_merkle && !need_tr09 {
            return true;
        }
        let Some(hdr) = hdr_opt.as_ref() else {
            return false;
        };
        let Some(parsed) = parse_block_transactions_checked(&blk.transactions) else {
            return false;
        };
        if need_merkle
            && compute_tru_merkle_root_from_parsed_checked(&parsed).as_deref()
                != Some(hdr.merkle_root.as_str())
        {
            return false;
        }
        if need_tr09 && !verify_tr09_block_commitment(blk, &parsed) {
            return false;
        }
        true
    };

    let parsed_stateless: Vec<(Option<super::scanner::TruBlockHeader>, bool, bool)> = if total_blocks < 16 {
        blocks
            .iter()
            .enumerate()
            .map(|(i, blk)| {
                let hdr_opt = parse_tru_block_header(&blk.header);
                let pow_ok = hdr_opt.as_ref().is_some_and(|hdr| {
                    compute_tru_block_hash(hdr).as_deref() == Some(blk.hash.as_str())
                        && check_tru_pow(&blk.hash, hdr.bits)
                });
                let merkle_ok = verify_block_payload(i, blk, &hdr_opt);
                (hdr_opt, pow_ok, merkle_ok)
            })
            .collect()
    } else {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8)
            .min(total_blocks);
        let chunk_size = total_blocks.div_ceil(workers);
        let mut chunks: Vec<Vec<(Option<super::scanner::TruBlockHeader>, bool, bool)>> = Vec::new();
        std::thread::scope(|s| {
            let handles: Vec<_> = blocks
                .chunks(chunk_size)
                .enumerate()
                .map(|(chunk_idx, chunk)| {
                    let base = chunk_idx * chunk_size;
                    s.spawn(move || {
                        chunk
                            .iter()
                            .enumerate()
                            .map(|(j, blk)| {
                                let hdr_opt = parse_tru_block_header(&blk.header);
                                let pow_ok = hdr_opt.as_ref().is_some_and(|hdr| {
                                    compute_tru_block_hash(hdr).as_deref()
                                        == Some(blk.hash.as_str())
                                        && check_tru_pow(&blk.hash, hdr.bits)
                                });
                                let merkle_ok = verify_block_payload(base + j, blk, &hdr_opt);
                                (hdr_opt, pow_ok, merkle_ok)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            chunks = handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect();
        });
        chunks.into_iter().flatten().collect()
    };

    let mut valid_count = total_blocks;
    for i in 0..total_blocks {
        let blk = &blocks[i];
        let Some((Some(ref hdr), pow_ok, merkle_ok)) = parsed_stateless.get(i) else {
            valid_count = i;
            break;
        };

        if !*pow_ok {
            warn!(
                "[TRU-CACHE] Block #{} failed hash/PoW threshold in cache; truncating to valid prefix #{}",
                blk.height, i
            );
            valid_count = i;
            break;
        }

        // 2. Chain continuity check across ALL cached blocks (#1..tip)
        if i > 0 {
            let prev_blk = &blocks[i - 1];
            if hdr.prev_hash != prev_blk.hash || blk.height != prev_blk.height + 1 {
                warn!(
                    "[TRU-CACHE] Continuity broken in cache at #{} -> #{}; truncating to valid prefix #{}",
                    prev_blk.height, blk.height, i
                );
                valid_count = i;
                break;
            }
        }

        // 3. Difficulty retarget across ALL blocks & Merkle Root checks
        if validate_expected_bits(blk.height, hdr.bits, |qh| {
            let idx = (qh as usize).checked_sub(1)?;
            if idx < i {
                parsed_stateless
                    .get(idx)
                    .and_then(|(h_opt, _, _)| h_opt.as_ref())
                    .map(|h| (h.timestamp, h.bits))
            } else {
                None
            }
        })
        .is_err()
        {
            warn!(
                "[TRU-CACHE] Block #{} failed nBits retarget check in cache; truncating to valid prefix #{}",
                blk.height, i
            );
            valid_count = i;
            break;
        }
        if !*merkle_ok {
            warn!(
                "[TRU-CACHE] Block #{} Merkle root invalid/mismatch in cache!; truncating to valid prefix #{}",
                blk.height, i
            );
            valid_count = i;
            break;
        }
    }

    blocks.truncate(valid_count);
    let tip_block = match blocks.last() {
        Some(b) => b,
        None => return Ok(None),
    };
    let tip_height = tip_block.height as u64;
    let tip_hash = tip_block.hash.clone();

    info!(
        "[TRU-CACHE] Successfully loaded {} blocks from {} ({:.2} MB compressed). Verified tail {} blocks 100% OK. Tip: #{} ({})",
        blocks.len(),
        path.display(),
        compressed_len as f64 / (1024.0 * 1024.0),
        blocks.len().saturating_sub(tail_start),
        tip_height,
        &tip_hash[..16.min(tip_hash.len())]
    );

    Ok(Some((blocks, tip_height, tip_hash)))
}

/// Atomically saves the verified block collection to a compressed gzip file.
pub fn save_cached_chain(
    path: &Path,
    blocks: &[BlockProto],
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if blocks.is_empty() {
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = path.with_extension(format!("tmp.{}.{}", std::process::id(), rand::random::<u32>()));
    let _ = fs::remove_file(&tmp_path);
    let file = File::create(&tmp_path)?;
    let writer = BufWriter::new(file);
    let mut flushed_writer = match super::scanner::chain_batch::write_chain_batch_pb_gzip_inner(blocks, writer) {
        Ok(w) => w,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(Box::new(std::io::Error::other(e)));
        }
    };
    if let Err(e) = std::io::Write::flush(&mut flushed_writer)
        .and_then(|_| flushed_writer.get_ref().sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(Box::new(e));
    }
    drop(flushed_writer);

    // Atomic replace
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(Box::new(e));
    }

    let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    debug!(
        "[TRU-CACHE] Saved {} blocks to {} ({:.2} MB compressed)",
        blocks.len(),
        path.display(),
        len as f64 / (1024.0 * 1024.0)
    );

    Ok(())
}

/// Removes only persisted blockchain cache files (`tru.dat` and staging temp
/// files) inside `data_dir`, leaving wallet vault and peer files untouched.
pub fn clear_cached_chain_files(data_dir: &Path) -> Vec<(&'static str, std::io::Result<()>)> {
    let mut results = Vec::new();
    for filename in ["tru.dat", "tru.tmp", "tru.dat.tmp"] {
        let path = data_dir.join(filename);
        match fs::remove_file(&path) {
            Ok(()) => results.push((filename, Ok(()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => results.push((filename, Err(e))),
        }
    }
    cleanup_orphan_tmp_files(data_dir);
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real_genesis_block() -> BlockProto {
        BlockProto {
            height: 1,
            hash: "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000".into(),
            header: "1|0000000000000000000000000000000000000000000000000000000000000000|daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1745982427|503382015|46045855".into(),
            transactions: vec![
                "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|47454e455349533a313734353938323432373a30||4294967295|5000000000|76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac".into(),
            ],
            chain_work: 1,
            token_metadata: String::new(),
        }
    }

    #[test]
    fn test_cache_roundtrip_and_compression() {
        let cache_file = std::env::temp_dir().join(format!("test_tru_pb_{}.dat", std::process::id()));
        let b1 = real_genesis_block();
        let blocks = vec![b1.clone()];

        save_cached_chain(&cache_file, &blocks).unwrap();
        assert!(cache_file.exists());
        let raw = fs::read(&cache_file).unwrap();
        assert!(raw.starts_with(super::super::scanner::chain_batch::CHAIN_BATCH_PB_MAGIC));

        let loaded = load_cached_chain(&cache_file, 10).unwrap().expect("TRUPB1 cache should load");
        assert_eq!(loaded.0, blocks);
        assert_eq!(loaded.1, 1);
        assert_eq!(loaded.2, b1.hash);
        let _ = fs::remove_file(&cache_file);
    }

    #[test]
    fn test_load_legacy_gzipped_json_cache_backward_compatible() {
        let cache_file = std::env::temp_dir().join(format!("test_tru_legacy_{}.dat", std::process::id()));
        let b1 = real_genesis_block();
        let blocks = vec![b1.clone()];
        let legacy_gz = super::super::scanner::chain_batch::encode_chain_batch_gzip(&blocks).unwrap();
        fs::write(&cache_file, &legacy_gz).unwrap();

        let loaded = load_cached_chain(&cache_file, 10).unwrap().expect("Legacy JSON+gzip cache should load");
        assert_eq!(loaded.0, blocks);
        assert_eq!(loaded.1, 1);
        assert_eq!(loaded.2, b1.hash);
        let _ = fs::remove_file(&cache_file);
    }

    #[test]
    fn test_clear_cached_chain_files_preserves_vault_and_peers() {
        let dir = std::env::temp_dir().join(format!("test_clear_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        for name in ["tru.dat", "tru.tmp", "tru.dat.tmp", "vault.dat", ".vault.key", ".testnet", "peers.dat"] {
            fs::write(dir.join(name), b"data").unwrap();
        }

        let outcomes = clear_cached_chain_files(&dir);
        assert_eq!(outcomes.len(), 3);
        assert!(outcomes.iter().all(|(_, res)| res.is_ok()));

        assert!(!dir.join("tru.dat").exists());
        assert!(!dir.join("tru.tmp").exists());
        assert!(!dir.join("tru.dat.tmp").exists());

        assert!(dir.join("vault.dat").exists());
        assert!(dir.join(".vault.key").exists());
        assert!(dir.join(".testnet").exists());
        assert!(dir.join("peers.dat").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
