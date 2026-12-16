use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SwapPipelineKind {
    Base,
    Solana,
}

impl SwapPipelineKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Solana => "solana",
        }
    }

    pub fn from_chain_str(s: &str) -> Self {
        if s.to_lowercase().contains("solana") {
            Self::Solana
        } else {
            Self::Base
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwapRole {
    Maker,
    Taker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwapDirection {
    SellTru = 1,
    BuyTru = 2,
}

impl SwapDirection {
    pub fn from_u8(val: u8) -> Option<Self> {
        match val {
            1 => Some(Self::SellTru),
            2 => Some(Self::BuyTru),
            _ => None,
        }
    }

    pub fn to_u8(&self) -> u8 {
        *self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwapStatus {
    Pending = 0,
    Completed = 1,
    Refunded = 2,
    Aborted = 3,
}

impl SwapStatus {
    pub fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Pending),
            1 => Some(Self::Completed),
            2 => Some(Self::Refunded),
            3 => Some(Self::Aborted),
            _ => None,
        }
    }
}

