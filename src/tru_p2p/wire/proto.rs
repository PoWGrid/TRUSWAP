pub const MAINNET_P2P_MAGIC: [u8; 4] = [0xec, 0x7c, 0x8f, 0xb9];
pub const MAINNET_NETWORK_ID: &str = "tru-mainnet";
pub const DEFAULT_P2P_PORT: u16 = 21833;
pub const HEADER_SIZE: usize = 4 + 4 + 4 + 32; // Magic(4) + Type(4) + Len(4) + Checksum(32) = 44 bytes
pub const MAX_FRAME_PAYLOAD: usize = 80 * 1024 * 1024; // 80 MB matching TRU-Core wire frame cap (64MB block + protobuf overhead)
pub const MAX_CONTROL_FRAME_PAYLOAD: usize = 64 * 1024; // 64 KiB cap for Version/VerAck/Ping/Pong/Height/Get*
pub const MAX_TX_FRAME_PAYLOAD: usize = 12 * 1024 * 1024; // 12 MiB cap matching TRU-Core max TX wire frame
pub const MAX_GOSSIP_FRAME_PAYLOAD: usize = 2 * 1024 * 1024; // 2 MiB cap for Addr/Inv/GetData

/// Per-message-type payload cap matching TRU-Core to prevent pre-handshake / control-message OOM DoS
/// while still accepting valid full-sized 64 MiB raw blocks wrapped in protobuf framing.
pub fn max_payload_for_type(msg_type: MessageType) -> usize {
    match msg_type {
        MessageType::Block => MAX_FRAME_PAYLOAD,
        MessageType::Tx => MAX_TX_FRAME_PAYLOAD,
        MessageType::Addr | MessageType::Inv | MessageType::GetData => MAX_GOSSIP_FRAME_PAYLOAD,
        _ => MAX_CONTROL_FRAME_PAYLOAD,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum MessageType {
    Version = 0,
    VerAck = 1,
    Addr = 2,
    Inv = 3,
    GetData = 4,
    Block = 5,
    Tx = 6,
    Ping = 7,
    Pong = 8,
    Chat = 9,
    Height = 10,
    GetBlock = 11,
    GetHeight = 12,
    BlockNotFound = 13,
}

impl MessageType {
    pub fn from_i32(v: i32) -> Option<Self> {
        match v {
            0 => Some(Self::Version),
            1 => Some(Self::VerAck),
            2 => Some(Self::Addr),
            3 => Some(Self::Inv),
            4 => Some(Self::GetData),
            5 => Some(Self::Block),
            6 => Some(Self::Tx),
            7 => Some(Self::Ping),
            8 => Some(Self::Pong),
            9 => Some(Self::Chat),
            10 => Some(Self::Height),
            11 => Some(Self::GetBlock),
            12 => Some(Self::GetHeight),
            13 => Some(Self::BlockNotFound),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BaseMessage {
    #[prost(int32, tag = "1")]
    pub r#type: i32,
    #[prost(bytes = "vec", tag = "2")]
    pub payload: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Version {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(string, tag = "2")]
    pub sub_version: String,
    #[prost(uint64, tag = "3")]
    pub services: u64,
    #[prost(uint64, tag = "4")]
    pub timestamp: u64,
    #[prost(string, tag = "5")]
    pub addr_recv: String,
    #[prost(string, tag = "6")]
    pub addr_from: String,
    #[prost(uint64, tag = "7")]
    pub nonce: u64,
    #[prost(string, tag = "8")]
    pub user_agent: String,
    #[prost(uint32, tag = "9")]
    pub start_height: u32,
    #[prost(string, tag = "10")]
    pub future_flag: String,
    #[prost(string, tag = "11")]
    pub network_id: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct VerAck {
    #[prost(string, tag = "1")]
    pub quantum_ack: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Addr {
    #[prost(string, repeated, tag = "1")]
    pub addresses: Vec<String>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Inv {
    #[prost(string, repeated, tag = "1")]
    pub inventory: Vec<String>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetData {
    #[prost(string, repeated, tag = "1")]
    pub inventory: Vec<String>,
}

#[derive(Clone, PartialEq, ::prost::Message, serde::Serialize, serde::Deserialize)]
pub struct BlockProto {
    #[prost(string, tag = "1")]
    pub hash: String,
    #[prost(string, tag = "2")]
    pub header: String,
    #[prost(string, repeated, tag = "3")]
    pub transactions: Vec<String>,
    #[prost(uint64, tag = "4")]
    pub chain_work: u64,
    #[prost(uint32, tag = "5")]
    pub height: u32,
    #[prost(string, tag = "6")]
    pub token_metadata: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BlockBatchProto {
    #[prost(message, repeated, tag = "1")]
    pub blocks: Vec<BlockProto>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TxProto {
    #[prost(string, tag = "1")]
    pub txid: String,
    #[prost(bytes = "vec", tag = "2")]
    pub raw: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Ping {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Pong {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HeightMessage {
    #[prost(uint64, tag = "1")]
    pub height: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetBlockRequest {
    #[prost(uint64, tag = "1")]
    pub height: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GetHeightRequest {
    #[prost(uint64, tag = "1")]
    pub timestamp: u64,
    #[prost(string, tag = "2")]
    pub requester_id: String,
}

