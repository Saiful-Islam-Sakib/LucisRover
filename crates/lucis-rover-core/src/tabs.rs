/// An ordered set of tabs with one active tab. Never empty.
#[derive(Debug, Clone)]
pub struct TabSet<T> {
    tabs: Vec<T>,
    active: usize,
}

impl<T> TabSet<T> {
    pub fn new(first: T) -> Self {
        Self {
            tabs: vec![first],
            active: 0,
        }
    }

    /// Builds a set from saved tabs; `None` if `tabs` is empty.
    pub fn from_vec(tabs: Vec<T>, active: usize) -> Option<Self> {
        (!tabs.is_empty()).then(|| Self {
            active: active.min(tabs.len() - 1),
            tabs,
        })
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &T {
        &self.tabs[self.active]
    }

    pub fn active_mut(&mut self) -> &mut T {
        &mut self.tabs[self.active]
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.tabs.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.tabs.iter_mut()
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// Inserts right after the active tab (browser behaviour) and returns its index.
    pub fn insert_after_active(&mut self, tab: T, activate: bool) -> usize {
        self.insert(self.active + 1, tab, activate)
    }

    /// Inserts at `index` (clamped to the end); the active tab stays the same unless `activate`.
    pub fn insert(&mut self, index: usize, tab: T, activate: bool) -> usize {
        let at = index.min(self.tabs.len());
        self.tabs.insert(at, tab);
        if activate {
            self.active = at;
        } else if at <= self.active {
            self.active += 1;
        }
        at
    }

    /// Removes a tab. The last remaining tab can't be closed.
    /// Closing the active tab activates its right neighbour, or the left one at the end.
    pub fn close(&mut self, index: usize) -> Option<T> {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if index < self.active || self.active >= self.tabs.len() {
            self.active -= 1;
        }
        Some(tab)
    }

    /// Activates the next (`+1`) or previous (`-1`) tab, wrapping around.
    pub fn cycle(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(n) as usize;
    }

    /// Moves a tab to a new position; the same tab stays active.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let n = self.tabs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let active_was_moved = self.active == from;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if active_was_moved {
            self.active = to;
        } else if from < self.active && to >= self.active {
            self.active -= 1;
        } else if from > self.active && to <= self.active {
            self.active += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(t: &TabSet<char>) -> String {
        t.iter().collect()
    }

    #[test]
    fn insert_close_cycle_and_move() {
        let mut t = TabSet::new('a');
        t.insert_after_active('b', true);
        t.insert_after_active('c', false);
        assert_eq!(items(&t), "abc");
        assert_eq!(*t.active(), 'b');

        t.cycle(1);
        assert_eq!(*t.active(), 'c');
        t.cycle(1);
        assert_eq!(*t.active(), 'a');
        t.cycle(-1);
        assert_eq!(*t.active(), 'c');

        // Moving keeps the same tab active.
        t.move_tab(2, 0);
        assert_eq!(items(&t), "cab");
        assert_eq!(*t.active(), 'c');
        t.move_tab(1, 2);
        assert_eq!(items(&t), "cba");
        assert_eq!(*t.active(), 'c');
        t.activate(1);
        t.move_tab(0, 2);
        assert_eq!(items(&t), "bac");
        assert_eq!(*t.active(), 'b');

        // Closing: left of active shifts it, active closes to the right neighbour, then left at end.
        t.activate(1);
        assert_eq!(t.close(0), Some('b'));
        assert_eq!(*t.active(), 'a');
        t.insert_after_active('d', false);
        assert_eq!(items(&t), "adc");
        assert_eq!(t.close(0), Some('a'));
        assert_eq!(*t.active(), 'd');
        t.activate(1);
        assert_eq!(t.close(1), Some('c'));
        assert_eq!(*t.active(), 'd');
        assert_eq!(t.close(0), None, "last tab stays open");

        assert!(TabSet::<char>::from_vec(vec![], 0).is_none());
        assert_eq!(
            TabSet::from_vec(vec!['x', 'y'], 9).unwrap().active_index(),
            1
        );

        // Inserting before the active tab keeps the same tab active.
        let mut t = TabSet::from_vec(vec!['a', 'b'], 1).unwrap();
        t.insert(0, 'z', false);
        assert_eq!(*t.active(), 'b');
        assert_eq!(t.insert(99, 'e', true), 3);
        assert_eq!(items(&t), "zabe");
    }
}
