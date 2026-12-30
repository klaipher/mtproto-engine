//! A fast hasher for maps keyed by identifiers this client makes itself: query and request ids
//! (counters) and the msg_ids of messages it sent. The standard library's SipHash-1-3 guards maps
//! against keys an attacker picks; these keys are never picked by a peer, and hashing them was about
//! a tenth of the reactor thread's time with many small calls in flight (sample of 1M calls, 128 in
//! flight: `RandomState::hash_one<RequestId>`, `DefaultHasher::write_u64`, `hash_one<QueryId>`).
//! Maps whose keys come from the server (answers it announces) keep the default hasher.

#![forbid(unsafe_code)]

use core::hash::{BuildHasherDefault, Hasher};
use std::collections::{HashMap, HashSet};

/// `HashMap` keyed by identifiers this client generated.
pub type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;
/// `HashSet` of identifiers this client generated.
pub type IdSet<K> = HashSet<K, BuildHasherDefault<IdHasher>>;

/// Multiplies by an odd 64-bit constant and folds the 128-bit product, so every input bit reaches
/// both the low bits (the table's bucket index) and the high bits (its control bytes): counters and
/// msg_ids, whose low bits are fixed (a client msg_id is divisible by 4), spread evenly.
#[derive(Debug, Default, Clone, Copy)]
pub struct IdHasher(u64);

const MULTIPLIER: u64 = 0x9e37_79b9_7f4a_7c15;

#[inline(always)]
fn fold(value: u64) -> u64 {
    let product = u128::from(value) * u128::from(MULTIPLIER);
    (product as u64) ^ ((product >> 64) as u64)
}

impl Hasher for IdHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.0 = fold(self.0.rotate_left(23) ^ value);
    }

    #[inline]
    fn write_i64(&mut self, value: i64) {
        self.write_u64(value as u64);
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::hash::BuildHasher;

    fn hash<T: core::hash::Hash>(value: T) -> u64 {
        BuildHasherDefault::<IdHasher>::default().hash_one(value)
    }

    #[test]
    fn different_ids_hash_differently_and_equal_ids_alike() {
        let mut seen = HashSet::new();
        for id in 0u64..100_000 {
            assert!(seen.insert(hash(id)), "{id}");
        }
        assert_eq!(hash(42u64), hash(42u64));
        assert_eq!(hash(-8i64), hash((-8i64) as u64));
        assert_ne!(hash((1u64, 2u64)), hash((2u64, 1u64)));
    }

    /// msg_ids step by 4 (and by many more within one second): the bucket bits (low) and the
    /// control-byte bits (top 7) must still take every value about equally often.
    #[test]
    fn msg_id_like_keys_spread_over_low_and_high_bits() {
        let base: u64 = 0x6789_abcd_0000_0000;
        let mut low = [0u32; 64];
        let mut high = [0u32; 128];
        let count = 64 * 1024;
        for index in 0..count {
            let value = hash(base + index * 4);
            low[(value & 63) as usize] += 1;
            high[(value >> 57) as usize] += 1;
        }
        let expected_low = count as u32 / 64;
        let expected_high = count as u32 / 128;
        assert!(low.iter().all(|n| n.abs_diff(expected_low) < expected_low / 4), "{low:?}");
        assert!(high.iter().all(|n| n.abs_diff(expected_high) < expected_high / 4), "{high:?}");
    }

    #[test]
    fn maps_behave_like_std_maps() {
        let mut map: IdMap<u64, u64> = IdMap::default();
        for id in 0..10_000u64 {
            map.insert(id * 4, id);
        }
        for id in (0..10_000u64).step_by(2) {
            assert_eq!(map.remove(&(id * 4)), Some(id));
        }
        assert_eq!(map.len(), 5_000);
        assert_eq!(map.get(&4), Some(&1));
        assert_eq!(map.get(&8), None);
        let set: IdSet<i64> = (0..100).collect();
        assert!(set.contains(&99) && !set.contains(&100));
    }
}
