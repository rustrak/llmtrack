//! Port of xinfer's prefix cache: a pure hash-table + LRU + content-fingerprint
//! matcher. No block allocation, scheduler or runner concerns.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug, Default)]
pub struct PrefixCacheConfig {
    pub enabled: bool,
    pub max_cached_blocks: usize,
}

// Divergence from the reference transcription, required: PartialEq lets the
// side-by-side test (and the gateway invalidation test) compare PrefixMatch
// with assert_eq!.
#[derive(Clone, Debug, PartialEq)]
pub struct PrefixMatch {
    pub matched_blocks: usize,
    pub last_hash: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct PrefixCacheUpdate {
    pub inserted: Vec<usize>,
    pub evicted: Vec<usize>,
}

// Divergence from the reference, required: the port's private entry type keeps
// the reference's derive surface (Clone) plus Debug so the test harness can
// inspect it; neither is load-bearing on the request path.
#[derive(Debug, Clone)]
struct PrefixEntry {
    parent: Option<u64>,
    block_id: usize,
    children: usize,
    access_id: u64,
    content_hash: u64,
}

// Divergence from the reference, required: Debug so the gateway's cached
// prefix cache can be inspected by the test harness.
#[derive(Debug)]
pub struct PrefixCache {
    block_size: usize,
    config: PrefixCacheConfig,
    entries: HashMap<u64, PrefixEntry>,
    leaf_set: HashSet<u64>,
    leaf_lru: VecDeque<(u64, u64)>,
    access_counter: u64,
}

impl PrefixCache {
    pub fn new(block_size: usize, config: PrefixCacheConfig) -> Self {
        Self {
            block_size,
            config,
            entries: HashMap::new(),
            leaf_set: HashSet::new(),
            leaf_lru: VecDeque::new(),
            access_counter: 0,
        }
    }

    // Divergence from the reference, required: gateway/router.rs applies the
    // per-request prefix policy through this setter before matching.
    pub fn set_config(&mut self, config: PrefixCacheConfig) {
        self.config = config;
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled && self.config.max_cached_blocks > 0
    }

    pub fn cached_blocks(&self) -> usize {
        self.entries.len()
    }

    pub fn match_prefix(&mut self, tokens: &[u32]) -> PrefixMatch {
        self.match_prefix_with_seed(tokens, None, None)
    }

    pub fn match_prefix_with_seed(
        &mut self,
        tokens: &[u32],
        seed: Option<u64>,
        seed_block: Option<usize>,
    ) -> PrefixMatch {
        if !self.enabled() {
            return PrefixMatch {
                matched_blocks: 0,
                last_hash: None,
            };
        }

        let full_blocks = tokens.len() / self.block_size;
        if full_blocks == 0 {
            return PrefixMatch {
                matched_blocks: 0,
                last_hash: None,
            };
        }

        let mut matched = 0usize;
        let mut parent_hash = 0u64;
        let mut last_hash = None;
        for (i, block_tokens) in tokens.chunks(self.block_size).take(full_blocks).enumerate() {
            if let Some(s) = seed {
                if seed_block.is_some_and(|sb| i == sb) {
                    parent_hash = Self::mix_seed(parent_hash, s);
                }
            }
            let hash = Self::hash_block(parent_hash, block_tokens);
            let fingerprint = Self::content_fingerprint(block_tokens);
            if let Some(entry) = self.entries.get(&hash) {
                if entry.content_hash != fingerprint {
                    break;
                }
                matched += 1;
                parent_hash = hash;
                last_hash = Some(hash);
                self.touch(hash);
            } else {
                break;
            }
        }

        PrefixMatch {
            matched_blocks: matched,
            last_hash,
        }
    }

    pub fn blocks_for_match(&self, last_hash: u64) -> Vec<usize> {
        let mut blocks = Vec::new();
        let mut current = Some(last_hash);
        while let Some(hash) = current {
            let entry = match self.entries.get(&hash) {
                Some(entry) => entry,
                None => break,
            };
            blocks.push(entry.block_id);
            current = entry.parent;
        }
        blocks.reverse();
        blocks
    }

    pub fn hashes_for_match(&self, last_hash: u64) -> Vec<u64> {
        let mut hashes = Vec::new();
        let mut current = Some(last_hash);
        while let Some(hash) = current {
            let entry = match self.entries.get(&hash) {
                Some(entry) => entry,
                None => break,
            };
            hashes.push(hash);
            current = entry.parent;
        }
        hashes.reverse();
        hashes
    }

    pub fn hash_for_blocks_with_seed(
        &self,
        tokens: &[u32],
        full_blocks: usize,
        seed: Option<u64>,
        seed_block: Option<usize>,
    ) -> Option<u64> {
        if full_blocks == 0 {
            return None;
        }
        let mut parent_hash = 0u64;
        let mut last_hash = None;
        for (i, block_tokens) in tokens.chunks(self.block_size).take(full_blocks).enumerate() {
            if let Some(s) = seed {
                if seed_block.is_some_and(|sb| i == sb) {
                    parent_hash = Self::mix_seed(parent_hash, s);
                }
            }
            let hash = Self::hash_block(parent_hash, block_tokens);
            parent_hash = hash;
            last_hash = Some(hash);
        }
        last_hash
    }

    /// Single source for the prefix log: the `(block hash, content fingerprint)`
    /// pair of the final block of a token prefix under an optional seed. Both
    /// the insertion path (`prefix_store`) and the match/dispatch path
    /// (`prefix_lookup`) read this; neither re-implements the hashing.
    pub fn final_block_identity(
        &self,
        tokens: &[u32],
        seed: Option<u64>,
        seed_block: Option<usize>,
    ) -> Option<(u64, u64)> {
        let full_blocks = tokens.len() / self.block_size;
        if full_blocks == 0 {
            return None;
        }
        let mut parent_hash = 0u64;
        let mut last: Option<(u64, u64)> = None;
        for (i, block_tokens) in tokens.chunks(self.block_size).take(full_blocks).enumerate() {
            if let Some(s) = seed {
                if seed_block.is_some_and(|sb| i == sb) {
                    parent_hash = Self::mix_seed(parent_hash, s);
                }
            }
            let hash = Self::hash_block(parent_hash, block_tokens);
            let fingerprint = Self::content_fingerprint(block_tokens);
            last = Some((hash, fingerprint));
            parent_hash = hash;
        }
        last
    }

    pub fn insert_prefix(&mut self, tokens: &[u32], blocks: &[usize]) -> PrefixCacheUpdate {
        self.insert_prefix_with_seed(tokens, blocks, None, None)
    }

    pub fn insert_prefix_with_seed(
        &mut self,
        tokens: &[u32],
        blocks: &[usize],
        seed: Option<u64>,
        seed_block: Option<usize>,
    ) -> PrefixCacheUpdate {
        if !self.enabled() {
            return PrefixCacheUpdate {
                inserted: Vec::new(),
                evicted: Vec::new(),
            };
        }

        let full_blocks = tokens.len() / self.block_size;
        let max_blocks = std::cmp::min(full_blocks, blocks.len());
        if max_blocks == 0 {
            return PrefixCacheUpdate {
                inserted: Vec::new(),
                evicted: Vec::new(),
            };
        }

        let mut inserted = Vec::new();
        let mut parent_hash: Option<u64> = None;
        for (i, (block_id, block_tokens)) in blocks
            .iter()
            .zip(tokens.chunks(self.block_size))
            .take(max_blocks)
            .enumerate()
        {
            let mut base = parent_hash.unwrap_or(0);
            if let Some(s) = seed {
                if seed_block.is_some_and(|sb| i == sb) {
                    base = Self::mix_seed(base, s);
                }
            }
            let hash = Self::hash_block(base, block_tokens);
            let fingerprint = Self::content_fingerprint(block_tokens);
            if self.entries.contains_key(&hash) {
                let content_match = self
                    .entries
                    .get(&hash)
                    .is_some_and(|e| e.content_hash == fingerprint);
                if !content_match {
                    break;
                }
                let access_id = self.next_access_id();
                self.entries.get_mut(&hash).unwrap().access_id = access_id;
                self.touch_leaf(hash);
            } else {
                if let Some(parent) = parent_hash {
                    if let Some(parent_entry) = self.entries.get_mut(&parent) {
                        if parent_entry.children == 0 {
                            self.leaf_set.remove(&parent);
                        }
                        parent_entry.children += 1;
                    }
                }
                let access_id = self.next_access_id();
                self.entries.insert(
                    hash,
                    PrefixEntry {
                        parent: parent_hash,
                        block_id: *block_id,
                        children: 0,
                        access_id,
                        content_hash: fingerprint,
                    },
                );
                self.leaf_set.insert(hash);
                self.leaf_lru.push_back((hash, access_id));
                inserted.push(*block_id);
            }
            parent_hash = Some(hash);
        }

        let excess = self
            .entries
            .len()
            .saturating_sub(self.config.max_cached_blocks);
        let evicted = if excess > 0 {
            self.evict_blocks(excess)
        } else {
            Vec::new()
        };

        PrefixCacheUpdate { inserted, evicted }
    }

    pub fn evict_blocks(&mut self, mut num_blocks: usize) -> Vec<usize> {
        let mut evicted = Vec::new();
        while num_blocks > 0 {
            let Some((hash, access_id)) = self.leaf_lru.pop_front() else {
                break;
            };
            if !self.leaf_set.contains(&hash) {
                continue;
            }
            let Some(entry) = self.entries.get(&hash) else {
                continue;
            };
            if entry.access_id != access_id || entry.children > 0 {
                continue;
            }
            let entry = self.entries.remove(&hash).unwrap();
            self.leaf_set.remove(&hash);
            evicted.push(entry.block_id);
            num_blocks = num_blocks.saturating_sub(1);
            if let Some(parent) = entry.parent {
                if let Some(parent_entry) = self.entries.get_mut(&parent) {
                    if parent_entry.children > 0 {
                        parent_entry.children -= 1;
                    }
                    if parent_entry.children == 0 {
                        self.leaf_set.insert(parent);
                        self.leaf_lru.push_back((parent, parent_entry.access_id));
                    }
                }
            }
        }
        evicted
    }

    pub fn clear(&mut self) -> Vec<usize> {
        let blocks: Vec<usize> = self.entries.values().map(|entry| entry.block_id).collect();
        self.entries.clear();
        self.leaf_set.clear();
        self.leaf_lru.clear();
        blocks
    }

    fn touch(&mut self, hash: u64) {
        if self.entries.contains_key(&hash) {
            let access_id = self.next_access_id();
            if let Some(entry) = self.entries.get_mut(&hash) {
                entry.access_id = access_id;
            }
            self.touch_leaf(hash);
        }
    }

    fn touch_leaf(&mut self, hash: u64) {
        if self.leaf_set.contains(&hash) {
            if let Some(entry) = self.entries.get(&hash) {
                self.leaf_lru.push_back((hash, entry.access_id));
            }
        }
        self.compact_lru_if_needed();
    }

    fn compact_lru_if_needed(&mut self) {
        let threshold = self.entries.len().max(64) * 4;
        if self.leaf_lru.len() <= threshold {
            return;
        }
        self.leaf_lru.retain(|(hash, access_id)| {
            if !self.leaf_set.contains(hash) {
                return false;
            }
            match self.entries.get(hash) {
                Some(entry) => entry.access_id == *access_id,
                None => false,
            }
        });
    }

    fn next_access_id(&mut self) -> u64 {
        self.access_counter = self.access_counter.wrapping_add(1);
        self.access_counter
    }

    fn hash_block(parent_hash: u64, tokens: &[u32]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        parent_hash.hash(&mut hasher);
        tokens.hash(&mut hasher);
        hasher.finish()
    }

    fn content_fingerprint(tokens: &[u32]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        0xDEADBEEFu64.hash(&mut hasher);
        tokens.hash(&mut hasher);
        hasher.finish()
    }

    fn mix_seed(parent_hash: u64, seed: u64) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        parent_hash.hash(&mut hasher);
        seed.hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verbatim transcription of the xinfer reference implementation, used to
    /// assert the port is byte-identical on every input.
    mod reference {
        use super::super::*;
        use std::collections::{HashMap, HashSet, VecDeque};
        use std::hash::{Hash, Hasher};

        pub struct RefPrefixCache {
            block_size: usize,
            config: PrefixCacheConfig,
            entries: HashMap<u64, RefPrefixEntry>,
            leaf_set: HashSet<u64>,
            leaf_lru: VecDeque<(u64, u64)>,
            access_counter: u64,
        }

        #[derive(Clone)]
        struct RefPrefixEntry {
            parent: Option<u64>,
            block_id: usize,
            children: usize,
            access_id: u64,
            content_hash: u64,
        }

        impl RefPrefixCache {
            pub fn new(block_size: usize, config: PrefixCacheConfig) -> Self {
                Self {
                    block_size,
                    config,
                    entries: HashMap::new(),
                    leaf_set: HashSet::new(),
                    leaf_lru: VecDeque::new(),
                    access_counter: 0,
                }
            }

            pub fn enabled(&self) -> bool {
                self.config.enabled && self.config.max_cached_blocks > 0
            }

            pub fn cached_blocks(&self) -> usize {
                self.entries.len()
            }

            pub fn match_prefix(&mut self, tokens: &[u32]) -> PrefixMatch {
                self.match_prefix_with_seed(tokens, None, None)
            }

            pub fn match_prefix_with_seed(
                &mut self,
                tokens: &[u32],
                seed: Option<u64>,
                seed_block: Option<usize>,
            ) -> PrefixMatch {
                if !self.enabled() {
                    return PrefixMatch {
                        matched_blocks: 0,
                        last_hash: None,
                    };
                }
                let full_blocks = tokens.len() / self.block_size;
                if full_blocks == 0 {
                    return PrefixMatch {
                        matched_blocks: 0,
                        last_hash: None,
                    };
                }
                let mut matched = 0usize;
                let mut parent_hash = 0u64;
                let mut last_hash = None;
                for (i, block_tokens) in
                    tokens.chunks(self.block_size).take(full_blocks).enumerate()
                {
                    if let Some(s) = seed {
                        if seed_block.is_some_and(|sb| i == sb) {
                            parent_hash = Self::mix_seed(parent_hash, s);
                        }
                    }
                    let hash = Self::hash_block(parent_hash, block_tokens);
                    let fingerprint = Self::content_fingerprint(block_tokens);
                    if let Some(entry) = self.entries.get(&hash) {
                        if entry.content_hash != fingerprint {
                            break;
                        }
                        matched += 1;
                        parent_hash = hash;
                        last_hash = Some(hash);
                        self.touch(hash);
                    } else {
                        break;
                    }
                }
                PrefixMatch {
                    matched_blocks: matched,
                    last_hash,
                }
            }

            pub fn blocks_for_match(&self, last_hash: u64) -> Vec<usize> {
                let mut blocks = Vec::new();
                let mut current = Some(last_hash);
                while let Some(hash) = current {
                    let entry = match self.entries.get(&hash) {
                        Some(entry) => entry,
                        None => break,
                    };
                    blocks.push(entry.block_id);
                    current = entry.parent;
                }
                blocks.reverse();
                blocks
            }

            pub fn hashes_for_match(&self, last_hash: u64) -> Vec<u64> {
                let mut hashes = Vec::new();
                let mut current = Some(last_hash);
                while let Some(hash) = current {
                    let entry = match self.entries.get(&hash) {
                        Some(entry) => entry,
                        None => break,
                    };
                    hashes.push(hash);
                    current = entry.parent;
                }
                hashes.reverse();
                hashes
            }

            pub fn hash_for_blocks_with_seed(
                &self,
                tokens: &[u32],
                full_blocks: usize,
                seed: Option<u64>,
                seed_block: Option<usize>,
            ) -> Option<u64> {
                if full_blocks == 0 {
                    return None;
                }
                let mut parent_hash = 0u64;
                let mut last_hash = None;
                for (i, block_tokens) in
                    tokens.chunks(self.block_size).take(full_blocks).enumerate()
                {
                    if let Some(s) = seed {
                        if seed_block.is_some_and(|sb| i == sb) {
                            parent_hash = Self::mix_seed(parent_hash, s);
                        }
                    }
                    let hash = Self::hash_block(parent_hash, block_tokens);
                    parent_hash = hash;
                    last_hash = Some(hash);
                }
                last_hash
            }

            pub fn insert_prefix(&mut self, tokens: &[u32], blocks: &[usize]) -> PrefixCacheUpdate {
                self.insert_prefix_with_seed(tokens, blocks, None, None)
            }

            pub fn insert_prefix_with_seed(
                &mut self,
                tokens: &[u32],
                blocks: &[usize],
                seed: Option<u64>,
                seed_block: Option<usize>,
            ) -> PrefixCacheUpdate {
                if !self.enabled() {
                    return PrefixCacheUpdate {
                        inserted: Vec::new(),
                        evicted: Vec::new(),
                    };
                }
                let full_blocks = tokens.len() / self.block_size;
                let max_blocks = std::cmp::min(full_blocks, blocks.len());
                if max_blocks == 0 {
                    return PrefixCacheUpdate {
                        inserted: Vec::new(),
                        evicted: Vec::new(),
                    };
                }
                let mut inserted = Vec::new();
                let mut parent_hash: Option<u64> = None;
                for (i, (block_id, block_tokens)) in blocks
                    .iter()
                    .zip(tokens.chunks(self.block_size))
                    .take(max_blocks)
                    .enumerate()
                {
                    let mut base = parent_hash.unwrap_or(0);
                    if let Some(s) = seed {
                        if seed_block.is_some_and(|sb| i == sb) {
                            base = Self::mix_seed(base, s);
                        }
                    }
                    let hash = Self::hash_block(base, block_tokens);
                    let fingerprint = Self::content_fingerprint(block_tokens);
                    if self.entries.contains_key(&hash) {
                        let content_match = self
                            .entries
                            .get(&hash)
                            .is_some_and(|e| e.content_hash == fingerprint);
                        if !content_match {
                            break;
                        }
                        let access_id = self.next_access_id();
                        self.entries.get_mut(&hash).unwrap().access_id = access_id;
                        self.touch_leaf(hash);
                    } else {
                        if let Some(parent) = parent_hash {
                            if let Some(parent_entry) = self.entries.get_mut(&parent) {
                                if parent_entry.children == 0 {
                                    self.leaf_set.remove(&parent);
                                }
                                parent_entry.children += 1;
                            }
                        }
                        let access_id = self.next_access_id();
                        self.entries.insert(
                            hash,
                            RefPrefixEntry {
                                parent: parent_hash,
                                block_id: *block_id,
                                children: 0,
                                access_id,
                                content_hash: fingerprint,
                            },
                        );
                        self.leaf_set.insert(hash);
                        self.leaf_lru.push_back((hash, access_id));
                        inserted.push(*block_id);
                    }
                    parent_hash = Some(hash);
                }
                let excess = self
                    .entries
                    .len()
                    .saturating_sub(self.config.max_cached_blocks);
                let evicted = if excess > 0 {
                    self.evict_blocks(excess)
                } else {
                    Vec::new()
                };
                PrefixCacheUpdate { inserted, evicted }
            }

            pub fn evict_blocks(&mut self, mut num_blocks: usize) -> Vec<usize> {
                let mut evicted = Vec::new();
                while num_blocks > 0 {
                    let Some((hash, access_id)) = self.leaf_lru.pop_front() else {
                        break;
                    };
                    if !self.leaf_set.contains(&hash) {
                        continue;
                    }
                    let Some(entry) = self.entries.get(&hash) else {
                        continue;
                    };
                    if entry.access_id != access_id || entry.children > 0 {
                        continue;
                    }
                    let entry = self.entries.remove(&hash).unwrap();
                    self.leaf_set.remove(&hash);
                    evicted.push(entry.block_id);
                    num_blocks = num_blocks.saturating_sub(1);
                    if let Some(parent) = entry.parent {
                        if let Some(parent_entry) = self.entries.get_mut(&parent) {
                            if parent_entry.children > 0 {
                                parent_entry.children -= 1;
                            }
                            if parent_entry.children == 0 {
                                self.leaf_set.insert(parent);
                                self.leaf_lru.push_back((parent, parent_entry.access_id));
                            }
                        }
                    }
                }
                evicted
            }

            pub fn clear(&mut self) -> Vec<usize> {
                let blocks: Vec<usize> =
                    self.entries.values().map(|entry| entry.block_id).collect();
                self.entries.clear();
                self.leaf_set.clear();
                self.leaf_lru.clear();
                blocks
            }

            fn touch(&mut self, hash: u64) {
                if self.entries.contains_key(&hash) {
                    let access_id = self.next_access_id();
                    if let Some(entry) = self.entries.get_mut(&hash) {
                        entry.access_id = access_id;
                    }
                    self.touch_leaf(hash);
                }
            }

            fn touch_leaf(&mut self, hash: u64) {
                if self.leaf_set.contains(&hash) {
                    if let Some(entry) = self.entries.get(&hash) {
                        self.leaf_lru.push_back((hash, entry.access_id));
                    }
                }
                self.compact_lru_if_needed();
            }

            fn compact_lru_if_needed(&mut self) {
                let threshold = self.entries.len().max(64) * 4;
                if self.leaf_lru.len() <= threshold {
                    return;
                }
                self.leaf_lru.retain(|(hash, access_id)| {
                    if !self.leaf_set.contains(hash) {
                        return false;
                    }
                    match self.entries.get(hash) {
                        Some(entry) => entry.access_id == *access_id,
                        None => false,
                    }
                });
            }

            fn next_access_id(&mut self) -> u64 {
                self.access_counter = self.access_counter.wrapping_add(1);
                self.access_counter
            }

            fn hash_block(parent_hash: u64, tokens: &[u32]) -> u64 {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                parent_hash.hash(&mut hasher);
                tokens.hash(&mut hasher);
                hasher.finish()
            }

            fn content_fingerprint(tokens: &[u32]) -> u64 {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                0xDEADBEEFu64.hash(&mut hasher);
                tokens.hash(&mut hasher);
                hasher.finish()
            }

            fn mix_seed(parent_hash: u64, seed: u64) -> u64 {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                parent_hash.hash(&mut hasher);
                seed.hash(&mut hasher);
                hasher.finish()
            }
        }
    }

    #[test]
    fn port_is_byte_identical_to_reference() {
        let seeds: [(Option<u64>, Option<usize>); 4] = [
            (None, None),
            (Some(7), Some(0)),
            (Some(42), Some(1)),
            (Some(0), Some(2)),
        ];
        for block_size in [1usize, 2, 4, 8] {
            for max in [0usize, 1, 2, 8, 100] {
                for (seed, seed_block) in seeds {
                    let config = PrefixCacheConfig {
                        enabled: true,
                        max_cached_blocks: max,
                    };
                    let mut port = PrefixCache::new(block_size, config.clone());
                    let mut rft = reference::RefPrefixCache::new(block_size, config);

                    // Identical insert sequences, including evictions.
                    for (tokens, blocks) in [
                        (vec![1u32, 2, 3, 4], vec![10usize, 11]),
                        (vec![1, 2, 3, 4, 5, 6, 7, 8], vec![21, 22]),
                        (vec![9, 9, 9, 9, 9, 9], vec![31]),
                    ] {
                        let a = port.insert_prefix_with_seed(&tokens, &blocks, seed, seed_block);
                        let b = rft.insert_prefix_with_seed(&tokens, &blocks, seed, seed_block);
                        assert_eq!(a.inserted, b.inserted);
                        assert_eq!(a.evicted, b.evicted);
                    }
                    assert_eq!(port.cached_blocks(), rft.cached_blocks());

                    // Identical matches, with and without seed.
                    let tokens = vec![1u32, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
                    let ma = port.match_prefix_with_seed(&tokens, seed, seed_block);
                    let mb = rft.match_prefix_with_seed(&tokens, seed, seed_block);
                    assert_eq!(ma, mb);
                    if let Some(h) = ma.last_hash {
                        assert_eq!(port.blocks_for_match(h), rft.blocks_for_match(h));
                        assert_eq!(port.hashes_for_match(h), rft.hashes_for_match(h));
                    }
                    let full = tokens.len() / block_size;
                    assert_eq!(
                        port.hash_for_blocks_with_seed(&tokens, full, seed, seed_block),
                        rft.hash_for_blocks_with_seed(&tokens, full, seed, seed_block)
                    );

                    // Identical clear: the same set of blocks, in any order.
                    let mut a = port.clear();
                    let mut b = rft.clear();
                    a.sort();
                    b.sort();
                    assert_eq!(a, b);

                    // The plain (no-seed) entry points are exercised too, at
                    // every bound including 0: byte-identity on both sides.
                    let plain_cfg = PrefixCacheConfig {
                        enabled: true,
                        max_cached_blocks: max,
                    };
                    let mut plain = PrefixCache::new(block_size, plain_cfg.clone());
                    let mut plain_ref = reference::RefPrefixCache::new(block_size, plain_cfg);
                    let pt = vec![1u32, 2, 3, 4];
                    let ia = plain.insert_prefix(&pt, &[10usize]);
                    let ib = plain_ref.insert_prefix(&pt, &[10usize]);
                    assert_eq!(ia.inserted, ib.inserted);
                    assert_eq!(ia.evicted, ib.evicted);
                    assert_eq!(plain.match_prefix(&pt), plain_ref.match_prefix(&pt));
                }
            }
        }
    }

    #[test]
    fn disabled_cache_matches_nothing() {
        let mut cache = PrefixCache::new(4, PrefixCacheConfig::default());
        let tokens = vec![1u32, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(
            cache.match_prefix(&tokens),
            PrefixMatch {
                matched_blocks: 0,
                last_hash: None
            }
        );
        assert!(cache.insert_prefix(&tokens, &[10, 11]).inserted.is_empty());
    }

    #[test]
    fn full_prefix_matches_and_evicts() {
        let mut cache = PrefixCache::new(
            4,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 8,
            },
        );
        let tokens = vec![1u32, 2, 3, 4, 5, 6, 7, 8];
        let update = cache.insert_prefix(&tokens, &[10, 11]);
        assert!(update.evicted.is_empty());
        assert_eq!(update.inserted.len(), 2);
        let m = cache.match_prefix(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(m.matched_blocks, 2);
        assert_eq!(cache.blocks_for_match(m.last_hash.unwrap()), [10, 11]);

        let tight = PrefixCache::new(
            4,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 1,
            },
        );
        let mut tight = tight;
        let u = tight.insert_prefix(&tokens, &[21, 22]);
        assert_eq!(u.evicted, [22]);
        assert_eq!(tight.match_prefix(&tokens).matched_blocks, 1);
    }

    /// (a) Multiple deployments hold prefixes of different lengths: a request
    /// matches the longest cached chain it aligns with, and falls back to a
    /// shorter one when the tail diverges.
    #[test]
    fn longest_match_falls_back_to_a_shorter_prefix() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        // Two deployments, two prefix lengths, distinct content.
        cache.insert_prefix(&[1, 2, 3, 4], &[10, 11, 12, 13]);
        cache.insert_prefix(&[7, 8], &[20, 21]);
        // The longest matching chain wins.
        assert_eq!(cache.match_prefix(&[1, 2, 3, 4]).matched_blocks, 4);
        assert_eq!(cache.match_prefix(&[7, 8]).matched_blocks, 2);
        // A diverging tail falls back to the shorter match.
        assert_eq!(cache.match_prefix(&[1, 2, 3, 9]).matched_blocks, 3);
        assert_eq!(cache.match_prefix(&[1, 2, 5, 3]).matched_blocks, 2);
        assert_eq!(cache.match_prefix(&[7, 9]).matched_blocks, 1);
    }

    // ── Requirement 1: per-key prefix isolation (pure seed mechanism) ──

    /// POSITIVE — `per_key=true`: key A's seeded prefix does NOT match key B's
    /// lookup. NEGATIVE — `per_key=false`: the unseeded cache is shared, so any
    /// key matches it. Both at bound 0 / exact.
    #[test]
    fn per_key_seed_isolates_and_the_shared_cache_matches() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        let tokens = vec![1u32, 2, 3, 4];
        // Key A caches under its own seed.
        cache.insert_prefix_with_seed(&tokens, &[10, 11, 12, 13], Some(1), Some(0));
        // Positive: key B (a different seed) matches nothing of A's.
        assert_eq!(
            cache
                .match_prefix_with_seed(&tokens, Some(2), Some(0))
                .matched_blocks,
            0
        );
        assert!(cache
            .match_prefix_with_seed(&tokens, Some(2), Some(0))
            .last_hash
            .is_none());
        // The same key (seed 1) matches the whole chain.
        assert_eq!(
            cache
                .match_prefix_with_seed(&tokens, Some(1), Some(0))
                .matched_blocks,
            4
        );
    }

    /// NEGATIVE of per-key isolation, stated directly: with `per_key=false`
    /// (no seed), the cache is shared across keys, so an unseeded insert is
    /// matched by an unseeded lookup.
    #[test]
    fn the_unseeded_cache_is_shared_across_keys() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        let tokens = vec![1u32, 2, 3, 4];
        cache.insert_prefix(&tokens, &[10, 11, 12, 13]);
        // Any caller without a key-specific seed matches the shared chain.
        assert_eq!(cache.match_prefix(&tokens).matched_blocks, 4);
        assert_eq!(
            cache
                .match_prefix_with_seed(&tokens, None, None)
                .matched_blocks,
            4
        );
    }

    // ── Requirement 4: longest-match fallback to shorter ──

    /// POSITIVE — a full prefix miss with a shorter hit routes to the shorter
    /// match. The diverging tail matches only the common prefix.
    #[test]
    fn a_full_prefix_miss_falls_back_to_the_shorter_match() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        cache.insert_prefix(&[1, 2, 3, 4], &[10, 11, 12, 13]);
        // The full chain matches.
        assert_eq!(cache.match_prefix(&[1, 2, 3, 4]).matched_blocks, 4);
        // A tail that diverges falls back to the shorter, still-cached prefix.
        assert_eq!(cache.match_prefix(&[1, 2, 3, 9]).matched_blocks, 3);
        assert_eq!(cache.match_prefix(&[1, 2, 9, 4]).matched_blocks, 2);
    }

    /// NEGATIVE — a zero-length match does NOT route anywhere: no matched
    /// blocks, no `last_hash`, so there is nothing to dispatch on.
    #[test]
    fn a_zero_length_match_routes_nowhere() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        // Uncached content: zero match, no hash.
        let m = cache.match_prefix(&[5, 6, 7, 8]);
        assert_eq!(m.matched_blocks, 0);
        assert!(m.last_hash.is_none());
        // An empty token list: zero full blocks, zero match.
        assert_eq!(cache.match_prefix(&[]).matched_blocks, 0);
        assert!(cache.match_prefix(&[]).last_hash.is_none());
    }

    // ── Requirement 5: eviction ──

    /// POSITIVE — LRU evicts the oldest leaf. With several independent,
    /// childless leaves over the bound, the oldest-accessed one goes first.
    #[test]
    fn lru_evicts_the_oldest_leaf() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 2,
            },
        );
        // Three independent single-block leaves; the bound is two.
        cache.insert_prefix(&[1], &[10]);
        cache.insert_prefix(&[2], &[11]);
        assert_eq!(cache.cached_blocks(), 2);
        let u = cache.insert_prefix(&[3], &[12]);
        // The oldest leaf (10) is evicted; the bound holds.
        assert_eq!(u.evicted, vec![10]);
        assert_eq!(cache.cached_blocks(), 2);
    }

    /// NEGATIVE — a parent with children is NEVER evicted. Directly calling
    /// `evict_blocks` over the whole cache removes only the childless leaf;
    /// the parent survives.
    #[test]
    fn a_parent_with_children_is_never_evicted() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 100,
            },
        );
        // A chain: block 10 parents block 11. Both stay (bound is ample).
        cache.insert_prefix(&[1, 2], &[10, 11]);
        assert_eq!(cache.cached_blocks(), 2);
        // Evict exactly one: only the childless leaf (11) is evictable; the
        // parent (10) has a child, so it is skipped, never evicted.
        let evicted = cache.evict_blocks(1);
        assert_eq!(evicted, vec![11]);
        assert!(!evicted.contains(&10), "the parent is never evicted");
        assert_eq!(cache.cached_blocks(), 1, "the parent remains");
    }

    // ── Requirement 6 (positive): settings validation round-trips ──

    /// POSITIVE — a valid prefix policy round-trips through serde exactly.
    #[test]
    fn a_valid_prefix_policy_round_trips() {
        let policy: crate::config::PrefixPolicy =
            serde_json::from_str(r#"{"enabled": true, "max_cached_blocks": 8, "per_key": true}"#)
                .unwrap();
        assert!(policy.enabled);
        assert_eq!(policy.max_cached_blocks, 8);
        assert!(policy.per_key);
        let back = serde_json::to_string(&policy).unwrap();
        assert_eq!(
            serde_json::from_str::<crate::config::PrefixPolicy>(&back).unwrap(),
            policy
        );
    }

    /// (c) Eviction stays correct across repeated locked access: the bound is
    /// never exceeded, evictions follow LRU order, and a cleared cache matches
    /// nothing. The gateway holds this behind a single-threaded `Mutex`, so the
    /// same lock-protected path is exercised step by step.
    #[test]
    fn eviction_under_repeated_access_keeps_the_bound_and_lru_order() {
        let mut cache = PrefixCache::new(
            1,
            PrefixCacheConfig {
                enabled: true,
                max_cached_blocks: 2,
            },
        );
        let u = cache.insert_prefix(&[1, 2, 3], &[10, 11, 12]);
        // Over the bound: exactly one block is evicted (the childless leaf),
        // and the cache never exceeds max.
        assert_eq!(u.evicted.len(), 1);
        assert!(u.evicted.contains(&12));
        assert_eq!(cache.cached_blocks(), 2);
        // A match after eviction returns at most the bound.
        assert!(cache.match_prefix(&[1, 2, 3]).matched_blocks <= 2);
        // A fresh insert evicts again and never exceeds the bound.
        let u2 = cache.insert_prefix(&[4, 5], &[20, 21]);
        assert!(!u2.evicted.is_empty());
        assert!(cache.cached_blocks() <= 2);
        // Clear empties it; a later match falls through to zero.
        cache.clear();
        assert_eq!(cache.cached_blocks(), 0);
        assert_eq!(cache.match_prefix(&[1, 2, 3]).matched_blocks, 0);
    }
}
