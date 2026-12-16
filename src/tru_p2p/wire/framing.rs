use prost::Message;
use sha2::{Digest, Sha256};

use super::proto::{
    max_payload_for_type, BaseMessage, MessageType, HEADER_SIZE, MAINNET_P2P_MAGIC,
};

/// Computes SHA256 checksum of data
pub fn compute_sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Encodes a BaseMessage into a TRU Patch 15B.1 wire frame:
/// [4B Magic][4B LE Type][4B LE Length][32B SHA256][Payload bytes (serialized BaseMessage)]
pub fn serialize_frame(msg: &BaseMessage) -> Vec<u8> {
    let mut payload = Vec::new();
    let _ = msg.encode(&mut payload);

    let checksum = compute_sha256(&payload);
    let msg_type = msg.r#type as u32;
    let length = payload.len() as u32;

    let mut frame = Vec::with_capacity(HEADER_SIZE + payload.len());
    frame.extend_from_slice(&MAINNET_P2P_MAGIC);
    frame.extend_from_slice(&msg_type.to_le_bytes());
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&checksum);
    frame.extend_from_slice(&payload);
    frame
}

/// Helper to wrap an inner protobuf message into a BaseMessage and frame it.
pub fn create_framed_message<T: ::prost::Message>(msg_type: MessageType, inner: &T) -> Vec<u8> {
    let mut inner_bytes = Vec::new();
    let _ = inner.encode(&mut inner_bytes);
    let base = BaseMessage {
        r#type: msg_type as i32,
        payload: inner_bytes,
    };
    serialize_frame(&base)
}

/// Tries to parse a complete frame from buffer.
pub fn deserialize_frame(buf: &[u8]) -> Result<Option<(BaseMessage, usize)>, String> {
    if buf.len() < 4 {
        return Ok(None);
    }

    if buf[0..4] != MAINNET_P2P_MAGIC {
        return Err(format!("Invalid TRU P2P magic: {:02x?}", &buf[0..4]));
    }

    if buf.len() < HEADER_SIZE {
        return Ok(None);
    }

    let raw_type = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let Some(msg_type) = MessageType::from_i32(raw_type as i32) else {
        return Err(format!("Invalid wire frame message type: {}", raw_type));
    };
    let length = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let max_allowed = max_payload_for_type(msg_type);

    if length > max_allowed {
        return Err(format!(
            "Frame {:?} declared oversized payload: {} bytes (max allowed: {})",
            msg_type, length, max_allowed
        ));
    }

    let total_size = HEADER_SIZE + length;
    if buf.len() < total_size {
        return Ok(None);
    }

    let received_checksum = &buf[12..44];
    let payload = &buf[HEADER_SIZE..total_size];
    let computed_checksum = compute_sha256(payload);

    if received_checksum != computed_checksum {
        return Err("SHA-256 frame checksum mismatch".to_string());
    }

    let base_msg =
        BaseMessage::decode(payload).map_err(|e| format!("BaseMessage decode error: {}", e))?;

    if base_msg.r#type as u32 != raw_type {
        return Err(format!(
            "Type mismatch: header declared {}, inner declared {}",
            raw_type, base_msg.r#type
        ));
    }

    Ok(Some((base_msg, total_size)))
}

