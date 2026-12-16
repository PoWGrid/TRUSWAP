use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::{Read, Write};

pub fn compress_payload(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|e| format!("Compression error: {}", e))?;
    encoder.finish().map_err(|e| format!("Compression finish error: {}", e))
}

pub fn decompress_payload(data: &[u8]) -> Result<Vec<u8>, String> {
    const MAX_DECOMPRESSED_VAULT_BYTES: u64 = 16 * 1024 * 1024; // 16 MB
    let decoder = DeflateDecoder::new(data);
    let mut decompressed = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_VAULT_BYTES + 1)
        .read_to_end(&mut decompressed)
        .map_err(|e| format!("Decompression error: {}", e))?;
    if decompressed.len() as u64 > MAX_DECOMPRESSED_VAULT_BYTES {
        return Err("Decompressed vault payload exceeds maximum allowed size (16 MB)".to_string());
    }
    Ok(decompressed)
}


