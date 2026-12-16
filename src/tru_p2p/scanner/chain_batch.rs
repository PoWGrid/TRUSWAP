use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Bytes;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use prost::Message;

use super::BlockScanner;
use crate::tru_p2p::wire::{BlockBatchProto, BlockProto};

pub const DEFAULT_CHAIN_BATCH_LIMIT: usize = 2000;
pub const MAX_CHAIN_BATCH_LIMIT: usize = 10_000;
pub const RELAY_BATCH_MIN_GAP: u64 = 200;
pub const CHAIN_BATCH_PB_MAGIC: &[u8; 8] = b"TRUPB1\0\0";
const MAX_DECOMPRESSED_BATCH_BYTES: usize = 256 * 1024 * 1024;
const MAX_COMPRESSED_BATCH_BYTES: usize = 64 * 1024 * 1024;

/// Derives the HTTP(S) chain batch endpoint URL from a configured relay WebSocket or HTTP URL.
pub fn relay_chain_batch_url_from_ws(relay_ws_url: &str) -> Option<String> {
    let trimmed = relay_ws_url.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (http_scheme, rest) = if let Some(r) = trimmed.strip_prefix("wss://") {
        ("https://", r)
    } else if let Some(r) = trimmed.strip_prefix("ws://") {
        ("http://", r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        ("https://", r)
    } else {
        let r = trimmed.strip_prefix("http://")?;
        ("http://", r)
    };

    let authority = rest.split('/').next().unwrap_or("").trim();
    if authority.is_empty() {
        return None;
    }

    Some(format!(
        "{}{}/explorer/api/chain/blocks",
        http_scheme, authority
    ))
}

/// Gzip-compresses a contiguous slice of verified blocks as JSON for legacy batch relay transport.
pub fn encode_chain_batch_gzip(blocks: &[BlockProto]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut encoder, blocks)
        .map_err(|e| format!("serialize chain batch: {}", e))?;
    encoder
        .finish()
        .map_err(|e| format!("finish gzip stream: {}", e))
}

/// Decompresses a gzip-encoded JSON array of `BlockProto` blocks from the relay within `max_bytes`.
pub fn decode_chain_batch_gzip_bounded(bytes: &[u8], max_bytes: usize) -> Result<Vec<BlockProto>, String> {
    let decoder = GzDecoder::new(bytes);
    let mut bounded = decoder.take(max_bytes as u64 + 1);
    let mut raw = Vec::new();
    bounded
        .read_to_end(&mut raw)
        .map_err(|e| format!("decompress json chain batch: {}", e))?;
    if raw.len() > max_bytes {
        return Err("decompressed json chain batch exceeds size limit".to_string());
    }
    serde_json::from_slice(&raw).map_err(|e| format!("decode chain batch: {}", e))
}

/// Decompresses a gzip-encoded JSON array of `BlockProto` blocks from the relay.
pub fn decode_chain_batch_gzip(bytes: &[u8]) -> Result<Vec<BlockProto>, String> {
    decode_chain_batch_gzip_bounded(bytes, MAX_DECOMPRESSED_BATCH_BYTES)
}

/// Streams `TRUPB1\0\0` magic + fast-gzipped `BlockBatchProto` bytes directly into `writer` without cloning `blocks`,
/// returning the underlying writer so callers can explicitly flush and fsync before atomic rename.
pub fn write_chain_batch_pb_gzip_inner<W: Write>(
    blocks: &[BlockProto],
    mut writer: W,
) -> Result<W, String> {
    writer
        .write_all(CHAIN_BATCH_PB_MAGIC)
        .map_err(|e| format!("write pb batch magic: {}", e))?;
    let mut encoder = GzEncoder::new(writer, Compression::fast());
    let mut scratch = Vec::with_capacity(4096);
    for blk in blocks {
        scratch.clear();
        prost::encoding::message::encode(1, blk, &mut scratch);
        encoder
            .write_all(&scratch)
            .map_err(|e| format!("compress pb block: {}", e))?;
    }
    let mut inner = encoder
        .finish()
        .map_err(|e| format!("finish pb gzip stream: {}", e))?;
    inner
        .flush()
        .map_err(|e| format!("flush pb gzip writer: {}", e))?;
    Ok(inner)
}

/// Streams `TRUPB1\0\0` magic + fast-gzipped `BlockBatchProto` bytes directly into `writer` without cloning `blocks`.
pub fn write_chain_batch_pb_gzip<W: Write>(
    blocks: &[BlockProto],
    writer: W,
) -> Result<(), String> {
    let _ = write_chain_batch_pb_gzip_inner(blocks, writer)?;
    Ok(())
}

/// Encodes a contiguous slice of verified blocks as `TRUPB1\0\0` + fast-gzipped protobuf.
pub fn encode_chain_batch_pb_gzip(blocks: &[BlockProto]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(blocks.len().saturating_mul(256).max(64));
    write_chain_batch_pb_gzip(blocks, &mut out)?;
    Ok(out)
}

/// Decodes gzipped `BlockBatchProto` payload read from after the 8-byte `TRUPB1\0\0` magic header.
pub fn read_chain_batch_pb_gzip<R: Read>(
    reader: R,
    max_bytes: usize,
) -> Result<Vec<BlockProto>, String> {
    let decoder = GzDecoder::new(reader);
    let mut bounded = decoder.take(max_bytes as u64 + 1);
    let mut raw = Vec::new();
    bounded
        .read_to_end(&mut raw)
        .map_err(|e| format!("decompress pb chain batch: {}", e))?;
    if raw.len() > max_bytes {
        return Err("decompressed pb chain batch exceeds size limit".to_string());
    }
    let batch = BlockBatchProto::decode(raw.as_slice())
        .map_err(|e| format!("decode pb chain batch: {}", e))?;
    Ok(batch.blocks)
}

/// Auto-decodes either `TRUPB1\0\0` gzipped protobuf or legacy gzipped JSON batches.
pub fn decode_chain_batch_bytes(bytes: &[u8]) -> Result<Vec<BlockProto>, String> {
    if let Some(payload) = bytes.strip_prefix(CHAIN_BATCH_PB_MAGIC) {
        read_chain_batch_pb_gzip(payload, MAX_DECOMPRESSED_BATCH_BYTES)
    } else {
        decode_chain_batch_gzip(bytes)
    }
}

pub(crate) async fn fetch_relay_chain_batch(
    client: &reqwest::Client,
    base_url: &str,
    from_height: u64,
    limit: usize,
) -> Result<(Vec<BlockProto>, Option<u64>), String> {
    let url = format!(
        "{}?from={}&limit={}&format=pb",
        base_url,
        from_height.max(1),
        limit
    );
    let mut resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("request {}: {}", url, e))?;

    if !resp.status().is_success() {
        return Err(format!("relay batch HTTP status {}", resp.status()));
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_COMPRESSED_BATCH_BYTES as u64)
    {
        return Err("relay batch content-length exceeds 64MB limit".to_string());
    }

    let tip_hint = resp
        .headers()
        .get("x-chain-tip-height")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let mut raw_bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("read relay batch chunk: {}", e))?
    {
        if raw_bytes.len().saturating_add(chunk.len()) > MAX_COMPRESSED_BATCH_BYTES {
            return Err("relay batch compressed body exceeds 64MB limit".to_string());
        }
        raw_bytes.extend_from_slice(&chunk);
    }

    let blocks = tokio::task::spawn_blocking(move || decode_chain_batch_bytes(&raw_bytes))
        .await
        .map_err(|e| format!("decode join error: {}", e))??;

    Ok((blocks, tip_hint))
}

pub(crate) fn build_relay_batch_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("build relay HTTP client: {}", e))
}

impl BlockScanner {
    /// Enables mirroring of verified canonical blocks so this instance (e.g. Relay) can serve batch downloads.
    pub fn enable_batch_export(&self) {
        self.batch_export_enabled.store(true, Ordering::SeqCst);
    }

    /// Configures the client batch download endpoint derived from the relay WebSocket URL.
    pub async fn set_relay_ws_url(&self, relay_ws_url: &str) {
        let url = relay_chain_batch_url_from_ws(relay_ws_url);
        *self.relay_batch_url.write().await = url;
    }

    /// Overrides the client batch download endpoint directly (primarily for local/integration tests).
    pub async fn set_relay_batch_url(&self, batch_url: Option<String>) {
        *self.relay_batch_url.write().await = batch_url;
    }

    pub(crate) async fn sync_verified_blocks_snapshot(&self, blocks: &[BlockProto]) {
        if !self.batch_export_enabled.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut guard = self.verified_blocks.write().await;
            *guard = blocks.to_vec();
        }
        self.batch_response_cache.write().await.clear();
    }

    pub(crate) async fn push_verified_block_snapshot(&self, blk: &BlockProto) {
        if !self.batch_export_enabled.load(Ordering::Relaxed) {
            return;
        }
        let mut guard = self.verified_blocks.write().await;
        if let Some(last) = guard.last_mut() {
            if blk.height <= last.height {
                if blk.height == last.height {
                    *last = blk.clone();
                }
                return;
            }
        }
        guard.push(blk.clone());
    }

    pub(crate) async fn truncate_verified_blocks_snapshot(&self, target_height: u64) {
        if !self.batch_export_enabled.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut guard = self.verified_blocks.write().await;
            guard.retain(|b| (b.height as u64) <= target_height);
        }
        self.batch_response_cache.write().await.clear();
    }

    /// Exports contiguous verified blocks as cached gzipped JSON or Protobuf (`use_pb`),
    /// caching finalized pages strictly more than 100 blocks behind tip.
    pub async fn export_encoded_chain_batch(
        &self,
        from_height: u64,
        limit: usize,
        use_pb: bool,
    ) -> Result<(Bytes, usize, u64), String> {
        let start_h = from_height.max(1);
        let bounded_limit = limit.clamp(1, MAX_CHAIN_BATCH_LIMIT);
        let current_tip = self
            .verified_blocks
            .read()
            .await
            .last()
            .map(|b| b.height as u64)
            .unwrap_or(0);

        if start_h.saturating_add(bounded_limit as u64) <= current_tip.saturating_sub(100) {
            let cache = self.batch_response_cache.read().await;
            if let Some((bytes, count)) = cache.get(&(start_h, bounded_limit, use_pb)) {
                return Ok((bytes.clone(), *count, current_tip));
            }
        }

        let (blocks, tip) = self.export_blocks_with_tip(start_h, bounded_limit).await;
        let count = blocks.len();
        let last_h = blocks.last().map(|b| b.height as u64).unwrap_or(0);

        let encoded = tokio::task::spawn_blocking(move || {
            if use_pb {
                encode_chain_batch_pb_gzip(&blocks)
            } else {
                encode_chain_batch_gzip(&blocks)
            }
        })
        .await
        .map_err(|e| format!("encode task failed: {}", e))??;

        let shared_bytes = Bytes::from(encoded);
        if count == bounded_limit && last_h > 0 && last_h + 100 <= tip {
            let mut cache = self.batch_response_cache.write().await;
            if cache.len() >= 128 {
                if let Some(evict_key) = cache.keys().next().copied() {
                    cache.remove(&evict_key);
                }
            }
            cache.insert((start_h, bounded_limit, use_pb), (shared_bytes.clone(), count));
        }

        Ok((shared_bytes, count, tip))
    }

    /// Returns up to `limit` strictly contiguous verified blocks starting at `from_height`, plus tip height.
    pub async fn export_blocks_with_tip(
        &self,
        from_height: u64,
        limit: usize,
    ) -> (Vec<BlockProto>, u64) {
        let start_h = from_height.max(1);
        let bounded_limit = limit.clamp(1, MAX_CHAIN_BATCH_LIMIT);
        let guard = self.verified_blocks.read().await;
        let tip = guard.last().map(|b| b.height as u64).unwrap_or(0);
        if guard.is_empty() || start_h > tip {
            return (Vec::new(), tip);
        }

        let start_idx = guard.partition_point(|b| (b.height as u64) < start_h);
        if start_idx >= guard.len() || (guard[start_idx].height as u64) != start_h {
            return (Vec::new(), tip);
        }

        let mut out = Vec::with_capacity(bounded_limit.min(guard.len() - start_idx));
        for (expected_h, blk) in (start_h..).zip(guard[start_idx..].iter()) {
            if out.len() >= bounded_limit || (blk.height as u64) != expected_h {
                break;
            }
            out.push(blk.clone());
        }
        (out, tip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::Orderbook;
    use crate::tru_p2p::TruP2PNode;
    use std::sync::Arc;

    #[test]
    fn test_relay_chain_batch_url_derivation() {
        assert_eq!(
            relay_chain_batch_url_from_ws("wss://tru.powgrid.xyz/orderbook").as_deref(),
            Some("https://tru.powgrid.xyz/explorer/api/chain/blocks")
        );
        assert_eq!(
            relay_chain_batch_url_from_ws("ws://127.0.0.1:8899/orderbook").as_deref(),
            Some("http://127.0.0.1:8899/explorer/api/chain/blocks")
        );
        assert_eq!(
            relay_chain_batch_url_from_ws("http://127.0.0.1:9900").as_deref(),
            Some("http://127.0.0.1:9900/explorer/api/chain/blocks")
        );
        assert_eq!(relay_chain_batch_url_from_ws("  "), None);
        assert_eq!(relay_chain_batch_url_from_ws("ws:///bad"), None);
    }

    #[test]
    fn test_encode_decode_chain_batch_gzip_roundtrip() {
        let blocks = vec![
            BlockProto {
                height: 1,
                hash: "aa".repeat(32),
                header: "hdr1".into(),
                transactions: vec!["tx1".into()],
                chain_work: 1,
                token_metadata: String::new(),
            },
            BlockProto {
                height: 2,
                hash: "bb".repeat(32),
                header: "hdr2".into(),
                transactions: vec![],
                chain_work: 2,
                token_metadata: String::new(),
            },
        ];
        let gz = encode_chain_batch_gzip(&blocks).unwrap();
        let decoded = decode_chain_batch_bytes(&gz).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].height, 1);
        assert_eq!(decoded[1].hash, "bb".repeat(32));

        let pb_gz = encode_chain_batch_pb_gzip(&blocks).unwrap();
        assert!(pb_gz.starts_with(CHAIN_BATCH_PB_MAGIC));
        let pb_decoded = decode_chain_batch_bytes(&pb_gz).unwrap();
        assert_eq!(pb_decoded, blocks);
    }

    #[tokio::test]
    async fn test_export_blocks_slice_contiguous_and_bounded() {
        let p2p = Arc::new(TruP2PNode::new(vec![]));
        let scanner = BlockScanner::new(p2p, Arc::new(Orderbook::new()));
        scanner.enable_batch_export();

        let sample: Vec<BlockProto> = (1..=5)
            .map(|h| BlockProto {
                height: h,
                hash: format!("{:064x}", h),
                header: String::new(),
                transactions: vec![],
                chain_work: h as u64,
                token_metadata: String::new(),
            })
            .collect();
        scanner.sync_verified_blocks_snapshot(&sample).await;

        let (s1, tip1) = scanner.export_blocks_with_tip(2, 2).await;
        assert_eq!(tip1, 5);
        assert_eq!(s1.iter().map(|b| b.height).collect::<Vec<_>>(), vec![2, 3]);

        let (s2, tip2) = scanner.export_blocks_with_tip(4, 100).await;
        assert_eq!(tip2, 5);
        assert_eq!(s2.iter().map(|b| b.height).collect::<Vec<_>>(), vec![4, 5]);

        let (s3, _) = scanner.export_blocks_with_tip(6, 10).await;
        assert!(s3.is_empty());

        scanner.truncate_verified_blocks_snapshot(3).await;
        let (s4, tip4) = scanner.export_blocks_with_tip(1, 10).await;
        assert_eq!(tip4, 3);
        assert_eq!(s4.len(), 3);
    }

    #[test]
    fn test_security_c4_chain_batch_gzip_bounded_rejects_oversized_payload() {
        let blocks: Vec<BlockProto> = (1..=5)
            .map(|h| BlockProto {
                height: h,
                hash: "aa".repeat(32),
                header: "hdr".into(),
                transactions: vec!["tx".repeat(10)],
                chain_work: h as u64,
                token_metadata: String::new(),
            })
            .collect();
        let gz = encode_chain_batch_gzip(&blocks).unwrap();
        let err = decode_chain_batch_gzip_bounded(&gz, 64).expect_err("oversized decompressed JSON batch must be rejected");
        assert!(err.contains("exceeds size limit"));
    }
}
