//! In-memory blob cache bounded by bytes.
//!
//! The cache maps the hash a server announced to the content that was fetched for it. It holds at most
//! `capacity` bytes of content; inserting beyond that evicts the least recently used entries first. The recency
//! order is a queue with lazy deletion: a use pushes a fresh `(hash, tick)` pair and the pair that no longer
//! matches the entry's tick is skipped when it reaches the front, so a lookup stays O(1) and the queue is
//! compacted when stale pairs outnumber live entries.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::ids::BlobHash;
use crate::redact::Len;

/// Stale queue pairs tolerated beyond the number of entries before the queue is rebuilt.
const COMPACT_SLACK: usize = 16;

struct Entry {
    content: Arc<[u8]>,
    /// The tick of the entry's newest queue pair.
    tick: u64,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("content", &Len(self.content.len()))
            .field("tick", &self.tick)
            .finish()
    }
}

/// Blob content by hash, bounded by the total number of bytes it holds.
#[derive(Debug)]
pub(crate) struct BlobCache {
    capacity: usize,
    used: usize,
    tick: u64,
    entries: HashMap<BlobHash, Entry>,
    order: VecDeque<(BlobHash, u64)>,
}

impl BlobCache {
    /// A cache holding at most `capacity` bytes; 0 holds nothing.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            used: 0,
            tick: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The bytes of content held.
    #[cfg(test)]
    pub(crate) fn used(&self) -> usize {
        self.used
    }

    /// The content of `hash`, which becomes the most recently used entry.
    pub(crate) fn get(&mut self, hash: &BlobHash) -> Option<Arc<[u8]>> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(hash)?;
        entry.tick = tick;
        let content = Arc::clone(&entry.content);
        self.order.push_back((hash.clone(), tick));
        self.compact();
        Some(content)
    }

    /// Stores `content` under `hash` as the most recently used entry and evicts what no longer fits. Content
    /// larger than the whole capacity is not stored.
    pub(crate) fn insert(&mut self, hash: BlobHash, content: Arc<[u8]>) {
        if content.len() > self.capacity {
            return;
        }
        let tick = self.next_tick();
        self.used += content.len();
        let entry = Entry { content, tick };
        if let Some(replaced) = self.entries.insert(hash.clone(), entry) {
            self.used -= replaced.content.len();
        }
        self.order.push_back((hash, tick));
        while self.used > self.capacity {
            let Some((oldest, tick)) = self.order.pop_front() else {
                break;
            };
            if self.entries.get(&oldest).is_some_and(|entry| entry.tick == tick)
                && let Some(removed) = self.entries.remove(&oldest)
            {
                self.used -= removed.content.len();
            }
        }
        self.compact();
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    /// Drops the stale pairs when they outnumber the entries by more than [`COMPACT_SLACK`].
    fn compact(&mut self) {
        if self.order.len() <= self.entries.len().saturating_mul(2).saturating_add(COMPACT_SLACK) {
            return;
        }
        let entries = &self.entries;
        self.order
            .retain(|(hash, tick)| entries.get(hash).is_some_and(|entry| entry.tick == *tick));
    }

    #[cfg(test)]
    fn queue_len(&self) -> usize {
        self.order.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(byte: u8) -> BlobHash {
        BlobHash::new(&[byte])
    }

    fn blob(len: usize) -> Arc<[u8]> {
        Arc::from(vec![0_u8; len])
    }

    #[test]
    fn blob_cache_evicts_lru_by_bytes() {
        let mut cache = BlobCache::new(100);
        cache.insert(hash(1), blob(40));
        cache.insert(hash(2), blob(40));
        // Using 1 makes 2 the least recently used.
        assert!(cache.get(&hash(1)).is_some());
        cache.insert(hash(3), blob(40));
        assert!(cache.get(&hash(2)).is_none(), "the least recently used entry went");
        assert!(cache.get(&hash(1)).is_some());
        assert!(cache.get(&hash(3)).is_some());
        assert_eq!(cache.used(), 80);
    }

    #[test]
    fn a_large_insert_evicts_several_entries() {
        let mut cache = BlobCache::new(100);
        for byte in 1..=4 {
            cache.insert(hash(byte), blob(25));
        }
        cache.insert(hash(9), blob(60));
        // 160 bytes do not fit: the three oldest entries go until 85 are left.
        assert_eq!(cache.used(), 85);
        for gone in 1..=3 {
            assert!(cache.get(&hash(gone)).is_none(), "{gone}");
        }
        assert!(cache.get(&hash(4)).is_some() && cache.get(&hash(9)).is_some());
    }

    #[test]
    fn content_larger_than_the_cache_is_not_stored() {
        let mut cache = BlobCache::new(10);
        cache.insert(hash(1), blob(4));
        cache.insert(hash(2), blob(11));
        assert!(cache.get(&hash(2)).is_none());
        assert!(cache.get(&hash(1)).is_some(), "an oversized insert evicts nothing");
        assert_eq!(cache.used(), 4);
        let mut disabled = BlobCache::new(0);
        disabled.insert(hash(1), blob(1));
        assert!(disabled.get(&hash(1)).is_none());
        disabled.insert(hash(1), blob(0));
        assert_eq!(disabled.used(), 0);
    }

    #[test]
    fn replacing_an_entry_adjusts_the_byte_count() {
        let mut cache = BlobCache::new(100);
        cache.insert(hash(1), blob(30));
        cache.insert(hash(1), blob(50));
        assert_eq!(cache.used(), 50);
        assert_eq!(cache.get(&hash(1)).unwrap().len(), 50);
        cache.insert(hash(2), blob(50));
        cache.insert(hash(3), blob(10));
        assert!(cache.get(&hash(1)).is_none(), "the replaced entry is the oldest now");
        assert_eq!(cache.used(), 60);
    }

    #[test]
    fn repeated_use_keeps_the_queue_bounded() {
        let mut cache = BlobCache::new(100);
        cache.insert(hash(1), blob(10));
        cache.insert(hash(2), blob(10));
        for _ in 0..10_000 {
            assert!(cache.get(&hash(1)).is_some());
        }
        assert!(cache.queue_len() <= 2 * 2 + COMPACT_SLACK + 1, "{}", cache.queue_len());
        // Compaction kept the order: 2 is still the oldest.
        cache.insert(hash(3), blob(85));
        assert!(cache.get(&hash(2)).is_none());
        assert!(cache.get(&hash(1)).is_some());
    }
}
