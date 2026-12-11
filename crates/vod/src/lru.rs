//! A map that remembers the order of use. Every use gets a new stamp, and a
//! tree from stamp to key holds the order, so no operation scans the entries.
use std::{
    collections::{BTreeMap, HashMap},
    hash::Hash,
};

struct Slot<V> {
    stamp: u64,
    value: V,
}

pub(crate) struct LruMap<K, V> {
    slots: HashMap<K, Slot<V>>,
    order: BTreeMap<u64, K>,
    next_stamp: u64,
}

impl<K, V> Default for LruMap<K, V> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            order: BTreeMap::new(),
            next_stamp: 0,
        }
    }
}

impl<K: Clone + Eq + Hash, V> LruMap<K, V> {
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.slots.contains_key(key)
    }
    /// The value for a change that does not count as a use.
    pub(crate) fn peek_mut(&mut self, key: &K) -> Option<&mut V> {
        self.slots.get_mut(key).map(|slot| &mut slot.value)
    }
    /// The value, with its key now the most recently used.
    pub(crate) fn touch(&mut self, key: &K) -> Option<&mut V> {
        let slot = self.slots.get_mut(key)?;
        if let Some(key) = self.order.remove(&slot.stamp) {
            slot.stamp = self.next_stamp;
            self.next_stamp += 1;
            self.order.insert(slot.stamp, key);
        }
        Some(&mut slot.value)
    }
    /// Stores the value as the most recently used one.
    pub(crate) fn insert(&mut self, key: K, value: V) {
        let stamp = self.next_stamp;
        self.next_stamp += 1;
        if let Some(old) = self.slots.insert(key.clone(), Slot { stamp, value }) {
            self.order.remove(&old.stamp);
        }
        self.order.insert(stamp, key);
    }
    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        let slot = self.slots.remove(key)?;
        self.order.remove(&slot.stamp);
        Some(slot.value)
    }
    pub(crate) fn pop_oldest(&mut self) -> Option<(K, V)> {
        let (_, key) = self.order.pop_first()?;
        let slot = self.slots.remove(&key)?;
        Some((key, slot.value))
    }
    /// Every entry, from the least to the most recently used.
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.order
            .values()
            .filter_map(|key| self.slots.get(key).map(|slot| (key, &slot.value)))
    }
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.order.clear();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// SplitMix64: the same numbers on every run.
    pub(crate) struct Random(pub(crate) u64);
    impl Random {
        pub(crate) fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        }
    }

    #[test]
    fn matches_a_linear_model_over_random_operations() {
        let mut random = Random(0x5EED);
        let mut map = LruMap::default();
        let mut model: VecDeque<(u64, u64)> = VecDeque::new();
        for step in 0..5000u64 {
            let key = random.below(48);
            let at = model.iter().position(|(k, _)| *k == key);
            match random.below(16) {
                0..=5 => {
                    map.insert(key, step);
                    if let Some(at) = at {
                        model.remove(at);
                    }
                    model.push_back((key, step));
                }
                6..=10 => {
                    let expected = at.and_then(|at| model.remove(at));
                    assert_eq!(map.touch(&key).copied(), expected.map(|(_, v)| v));
                    model.extend(expected);
                }
                11..=12 => {
                    let expected = at.and_then(|at| model.remove(at));
                    assert_eq!(map.remove(&key), expected.map(|(_, v)| v));
                }
                13 => {
                    if let Some(value) = map.peek_mut(&key) {
                        *value += 1;
                    }
                    if let Some(at) = at {
                        model[at].1 += 1;
                    }
                }
                _ => assert_eq!(map.pop_oldest(), model.pop_front()),
            }
            assert_eq!(map.len(), model.len(), "step {step}");
            assert!(
                map.iter().map(|(k, v)| (*k, *v)).eq(model.iter().copied()),
                "step {step}"
            );
            assert_eq!(
                map.contains_key(&key),
                model.iter().any(|(k, _)| *k == key),
                "step {step}"
            );
        }
        map.clear();
        assert_eq!((map.len(), map.iter().count()), (0, 0));
    }
}
