//! Insertion-ordered set that forgets its oldest entry past capacity, as
//! iOS `BoundedCache` with `refreshOrder: false`: a repeat neither refreshes
//! nor reorders, so the oldest-inserted id is the one dropped.

use std::collections::{HashSet, VecDeque};
use std::hash::Hash;

/// Holds at most `CAP` items; a `CAP` of 0 holds 1, so the latest insert
/// is always held.
pub(crate) struct BoundedSet<T, const CAP: usize> {
    items: HashSet<T>,
    order: VecDeque<T>,
}

impl<T, const CAP: usize> Default for BoundedSet<T, CAP> {
    fn default() -> Self {
        Self { items: HashSet::new(), order: VecDeque::new() }
    }
}

impl<T: Eq + Hash + Clone, const CAP: usize> BoundedSet<T, CAP> {
    /// True when `item` was not held, dropping the oldest entry if this one
    /// takes the set past capacity.
    pub(crate) fn insert(&mut self, item: T) -> bool {
        if !self.items.insert(item.clone()) {
            return false;
        }
        self.order.push_back(item);
        if self.order.len() > CAP.max(1) {
            if let Some(oldest) = self.order.pop_front() {
                self.items.remove(&oldest);
            }
        }
        true
    }

    pub(crate) fn contains(&self, item: &T) -> bool {
        self.items.contains(item)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedSet;

    #[test]
    fn a_repeat_is_refused_and_does_not_refresh() {
        let mut set = BoundedSet::<_, 2>::default();
        assert!(set.insert("a"));
        assert!(!set.insert("a"), "repeat");
        assert!(set.insert("b"));
        assert!(!set.insert("a"), "still held");
        assert!(set.insert("c"), "past capacity");
        assert!(!set.contains(&"a"), "oldest inserted goes, though seen last");
        assert!(set.contains(&"b") && set.contains(&"c"));
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn capacity_holds_exactly_and_zero_means_one() {
        let mut set = BoundedSet::<_, 3>::default();
        for i in 0..10 {
            set.insert(i);
        }
        assert_eq!(set.len(), 3);
        assert!(set.contains(&7) && set.contains(&9) && !set.contains(&6));
        let mut one = BoundedSet::<_, 0>::default();
        one.insert(1);
        one.insert(2);
        assert!(one.contains(&2) && !one.contains(&1));
    }
}
