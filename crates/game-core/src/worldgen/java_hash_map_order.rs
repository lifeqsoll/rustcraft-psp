//! Iteration order for the Java 8 `HashMap<Long, V>` used by 1.5.2 structures.
//!
//! This models the default-capacity, linked-bin portion of the JDK 8 map. A
//! collision that would treeify a bin is reported explicitly because tree-bin
//! iteration has not yet been implemented; callers must not silently substitute
//! a different order.

use alloc::vec::Vec;

const INITIAL_CAPACITY: usize = 16;
const MAXIMUM_CAPACITY: usize = 1 << 30;
const TREEIFY_THRESHOLD: usize = 8;
const MIN_TREEIFY_CAPACITY: usize = 64;

/// Failure to preserve the observed Java 8 map behavior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JavaLongHashMapOrderError {
    /// A required backing allocation could not be reserved.
    AllocationFailed,
    /// The table would exceed Java's maximum supported capacity.
    CapacityOverflow,
    /// Java would convert a linked collision bin to a tree bin.
    TreeBinIterationUnsupported,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    key: i64,
    hash: u32,
    next: Option<usize>,
}

/// The insertion and `HashMap.values()` order of Java 8 Long-key map entries.
///
/// The caller supplies entries in their original insertion order. Resizes split
/// each old collision chain into low/high chains while preserving order, as the
/// observed JDK 8 implementation does.
#[derive(Debug, Default)]
pub struct JavaLongHashMapOrder {
    buckets: Vec<Option<usize>>,
    entries: Vec<Entry>,
}

impl JavaLongHashMapOrder {
    /// Creates an empty map. Java's initial 16-bucket table is allocated on the
    /// first insertion, so an empty map reports zero capacity.
    pub const fn new() -> Self {
        Self {
            buckets: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// Number of distinct keys inserted so far.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map contains no keys.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Current table capacity; zero corresponds to Java's not-yet-allocated table.
    pub fn capacity(&self) -> usize {
        self.buckets.len()
    }

    /// Length of the longest linked bucket chain currently in the map.
    pub fn max_bin_len(&self) -> usize {
        self.buckets
            .iter()
            .filter_map(|head| *head)
            .map(|mut entry| {
                let mut length = 0;
                loop {
                    length += 1;
                    match self.entries[entry].next {
                        Some(next) => entry = next,
                        None => return length,
                    }
                }
            })
            .max()
            .unwrap_or(0)
    }

    /// Inserts a packed Java chunk key, returning `false` for an existing key.
    pub fn insert(&mut self, key: i64) -> Result<bool, JavaLongHashMapOrderError> {
        let hash = java_hash(key);
        let old_capacity = self.capacity();
        let old_bucket = if old_capacity == 0 {
            None
        } else {
            self.buckets
                .get(hash as usize & (old_capacity - 1))
                .copied()
        };

        let mut bucket_len = 0;
        let mut node = old_bucket.flatten();
        while let Some(index) = node {
            let entry = &self.entries[index];
            if entry.hash == hash && entry.key == key {
                return Ok(false);
            }
            bucket_len += 1;
            node = entry.next;
        }

        let next_len = self
            .entries
            .len()
            .checked_add(1)
            .ok_or(JavaLongHashMapOrderError::CapacityOverflow)?;
        let mut next_capacity = if old_capacity == 0 {
            INITIAL_CAPACITY
        } else {
            old_capacity
        };

        // Java calls treeifyBin after appending the ninth linked-bin node.
        // Below 64 buckets, that call resizes instead of building a tree.
        if bucket_len >= TREEIFY_THRESHOLD {
            if old_capacity >= MIN_TREEIFY_CAPACITY {
                return Err(JavaLongHashMapOrderError::TreeBinIterationUnsupported);
            }
            next_capacity = grow_capacity(next_capacity)?;
        }

        while next_len > load_threshold(next_capacity) {
            next_capacity = grow_capacity(next_capacity)?;
        }

        self.entries
            .try_reserve(1)
            .map_err(|_| JavaLongHashMapOrderError::AllocationFailed)?;
        if next_capacity != old_capacity {
            self.resize_to(next_capacity)?;
        }

        let bucket = hash as usize & (self.capacity() - 1);
        let new_index = self.entries.len();
        self.entries.push(Entry {
            key,
            hash,
            next: None,
        });
        match self.buckets[bucket] {
            None => self.buckets[bucket] = Some(new_index),
            Some(mut tail) => {
                while let Some(next) = self.entries[tail].next {
                    tail = next;
                }
                self.entries[tail].next = Some(new_index);
            }
        }
        Ok(true)
    }

    /// Iterates keys in Java `HashMap.values()` bucket/chain order.
    pub fn iter(&self) -> JavaLongHashMapOrderIter<'_> {
        JavaLongHashMapOrderIter {
            map: self,
            next_bucket: 0,
            next_entry: None,
        }
    }

    fn resize_to(&mut self, capacity: usize) -> Result<(), JavaLongHashMapOrderError> {
        let mut buckets = Vec::new();
        buckets
            .try_reserve_exact(capacity)
            .map_err(|_| JavaLongHashMapOrderError::AllocationFailed)?;
        buckets.resize(capacity, None);

        // Tails let the stable low/high split preserve each old chain without
        // allocating while the existing nodes are being relinked.
        let mut tails: Vec<Option<usize>> = Vec::new();
        tails
            .try_reserve_exact(capacity)
            .map_err(|_| JavaLongHashMapOrderError::AllocationFailed)?;
        tails.resize(capacity, None);

        for old_head in self.buckets.iter().copied() {
            let mut current = old_head;
            while let Some(index) = current {
                let old_next = self.entries[index].next;
                let bucket = self.entries[index].hash as usize & (capacity - 1);
                self.entries[index].next = None;
                if let Some(tail) = tails[bucket] {
                    self.entries[tail].next = Some(index);
                } else {
                    buckets[bucket] = Some(index);
                }
                tails[bucket] = Some(index);
                current = old_next;
            }
        }

        self.buckets = buckets;
        Ok(())
    }
}

/// Iterator returned by [`JavaLongHashMapOrder::iter`].
pub struct JavaLongHashMapOrderIter<'a> {
    map: &'a JavaLongHashMapOrder,
    next_bucket: usize,
    next_entry: Option<usize>,
}

impl Iterator for JavaLongHashMapOrderIter<'_> {
    type Item = i64;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(index) = self.next_entry {
                let entry = &self.map.entries[index];
                self.next_entry = entry.next;
                return Some(entry.key);
            }
            let head = self.map.buckets.get(self.next_bucket).copied()?;
            self.next_bucket += 1;
            self.next_entry = head;
        }
    }
}

/// Packs chunk coordinates using the original 1.5.2 `zu.a(int,int)` layout.
pub const fn java_chunk_key(x: i32, z: i32) -> i64 {
    ((x as u32 as u64) | ((z as u32 as u64) << 32)) as i64
}

fn java_hash(key: i64) -> u32 {
    let bits = key as u64;
    let raw = bits as u32 ^ (bits >> 32) as u32;
    raw ^ (raw >> 16)
}

fn load_threshold(capacity: usize) -> usize {
    capacity - capacity / 4
}

fn grow_capacity(capacity: usize) -> Result<usize, JavaLongHashMapOrderError> {
    if capacity >= MAXIMUM_CAPACITY {
        return Err(JavaLongHashMapOrderError::CapacityOverflow);
    }
    capacity
        .checked_mul(2)
        .filter(|next| *next <= MAXIMUM_CAPACITY)
        .ok_or(JavaLongHashMapOrderError::CapacityOverflow)
}
