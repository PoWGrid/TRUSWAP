pub mod evm;
pub mod solana;
pub mod types;

pub use evm::{BaseSwapOrder, BaseWatcher, EvmSwapOrder, EvmWatcher};
pub use solana::{SolanaSwapOrder, SolanaWatcher};
pub use types::*;

use std::collections::{HashSet, VecDeque};

/// FIFO-bounded deduplication set preventing random recent-item eviction.
pub(crate) struct BoundedSeenIds {
    set: HashSet<String>,
    order: VecDeque<String>,
    max_entries: usize,
}

impl BoundedSeenIds {
    pub(crate) fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            set: HashSet::with_capacity(cap),
            order: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    pub(crate) fn insert(&mut self, key: String) -> bool {
        if !self.set.insert(key.clone()) {
            return false;
        }
        self.order.push_back(key);
        while self.order.len() > self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedSeenIds;

    #[test]
    fn test_shared_bounded_seen_ids_fifo_order() {
        let mut seen = BoundedSeenIds::new(2);
        assert!(seen.insert("x".to_string()));
        assert!(!seen.insert("x".to_string()));
        assert!(seen.insert("y".to_string()));
        assert!(seen.insert("z".to_string()));
        assert!(seen.insert("x".to_string()), "Oldest key must be evicted first");
        assert!(!seen.insert("z".to_string()), "Newest key must remain deduplicated");
    }
}
