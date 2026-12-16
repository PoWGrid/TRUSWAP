//! Low-level Solana SBF runtime definitions, syscalls, and zero-allocation deserializer.
//!
//! Provides direct zero-copy access to Solana BPF input memory without external dependencies.

pub mod cpi;
pub mod deserialize;
pub mod syscalls;
pub mod types;

pub use cpi::*;
pub use deserialize::*;
pub use syscalls::*;
pub use types::*;

