use super::*;
use prost::Message;

#[test]
fn test_wire_framing_roundtrip() {
    let version = Version {
        version: 2025,
        sub_version: "TRUSWAP-LE/1.0.0".to_string(),
        services: 1,
        timestamp: 1745982427,
        addr_recv: "127.0.0.1:21833".to_string(),
        addr_from: "0.0.0.0:0".to_string(),
        nonce: 999888777,
        user_agent: "TRUSWAP-LE".to_string(),
        start_height: 105,
        future_flag: "TestFlag=1".to_string(),
        network_id: "tru-mainnet".to_string(),
    };

    let frame = create_framed_message(MessageType::Version, &version);
    assert!(frame.len() > HEADER_SIZE);
    assert_eq!(&frame[0..4], &MAINNET_P2P_MAGIC);

    let parsed = deserialize_frame(&frame).expect("Should deserialize frame");
    assert!(parsed.is_some());
    let (base_msg, consumed) = parsed.unwrap();
    assert_eq!(consumed, frame.len());
    assert_eq!(base_msg.r#type, MessageType::Version as i32);

    let decoded_version = Version::decode(&base_msg.payload[..]).expect("Decode version");
    assert_eq!(decoded_version.version, 2025);
    assert_eq!(decoded_version.network_id, "tru-mainnet");
    assert_eq!(decoded_version.start_height, 105);
}

#[test]
fn test_corrupted_checksum_fails() {
    let ping = Ping { nonce: 12345 };
    let mut frame = create_framed_message(MessageType::Ping, &ping);
    // Corrupt payload
    let last = frame.len() - 1;
    frame[last] ^= 0xff;

    let res = deserialize_frame(&frame);
    assert!(res.is_err());
    assert!(res.unwrap_err().contains("checksum mismatch"));
}

#[test]
fn test_invalid_message_type_fails() {
    let ping = Ping { nonce: 12345 };
    let mut frame = create_framed_message(MessageType::Ping, &ping);
    // Overwrite type field (bytes 4..8) with invalid type 999
    let bad_type = 999u32.to_le_bytes();
    frame[4..8].copy_from_slice(&bad_type);

    let res = deserialize_frame(&frame);
    assert!(res.is_err());
    assert!(res.unwrap_err().contains("Invalid wire frame message type: 999"));
}

