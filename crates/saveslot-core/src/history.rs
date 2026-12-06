//! Back / forward navigation (NAV-7): a linear history of places with a cursor, like a browser's.
//! Visiting a place after going back drops the places that were ahead.

/// At most this many places are kept.
pub const HISTORY_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History<T> {
    entries: Vec<T>,
    /// Index of the current place (meaningless while empty).
    pos: usize,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            pos: 0,
        }
    }
}

impl<T: PartialEq + Clone> History<T> {
    pub fn current(&self) -> Option<&T> {
        self.entries.get(self.pos)
    }

    /// Visit `place`. Visiting the place we are already at changes nothing.
    pub fn visit(&mut self, place: T) {
        if self.current() == Some(&place) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.pos + 1);
        }
        self.entries.push(place);
        if self.entries.len() > HISTORY_LIMIT {
            self.entries.remove(0);
        }
        self.pos = self.entries.len() - 1;
    }

    pub fn can_back(&self) -> bool {
        self.pos > 0 && !self.entries.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        self.pos + 1 < self.entries.len()
    }

    /// Step back to the previous place that satisfies `usable` (places that no longer exist are
    /// skipped); the cursor stays put when there is none.
    pub fn back(&mut self, usable: impl Fn(&T) -> bool) -> Option<T> {
        let ix = (0..self.pos).rev().find(|&i| usable(&self.entries[i]))?;
        self.pos = ix;
        self.entries.get(ix).cloned()
    }

    pub fn forward(&mut self, usable: impl Fn(&T) -> bool) -> Option<T> {
        let ix = (self.pos + 1..self.entries.len()).find(|&i| usable(&self.entries[i]))?;
        self.pos = ix;
        self.entries.get(ix).cloned()
    }

    /// Forget every place for which `keep` is false (a tab was closed). The cursor keeps pointing
    /// at the same place, or at the nearest earlier one if that place is gone.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        let kept_before = self.entries[..(self.pos + 1).min(self.entries.len())]
            .iter()
            .filter(|e| keep(e))
            .count();
        self.entries.retain(|e| keep(e));
        self.pos = kept_before.saturating_sub(1);
        // Neighbouring duplicates left by the removal collapse into one.
        let mut i = 1;
        while i < self.entries.len() {
            if self.entries[i] == self.entries[i - 1] {
                self.entries.remove(i);
                if i <= self.pos {
                    self.pos -= 1;
                }
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(v: &[u32]) -> History<u32> {
        let mut h = History::default();
        for x in v {
            h.visit(*x);
        }
        h
    }

    #[test]
    fn back_and_forward_walk_the_visited_places() {
        let mut h = h(&[1, 2, 3]);
        assert_eq!(h.back(|_| true), Some(2));
        assert_eq!(h.back(|_| true), Some(1));
        assert_eq!(h.back(|_| true), None);
        assert_eq!(h.forward(|_| true), Some(2));
        assert!(h.can_forward() && h.can_back());
    }

    #[test]
    fn visiting_after_going_back_drops_the_future() {
        let mut h = h(&[1, 2, 3]);
        h.back(|_| true);
        h.visit(9);
        assert!(!h.can_forward());
        assert_eq!(h.back(|_| true), Some(2));
    }

    #[test]
    fn revisiting_the_current_place_is_a_no_op() {
        let mut h = h(&[1, 1, 2, 2]);
        assert_eq!(h.back(|_| true), Some(1));
        assert!(!h.can_back());
    }

    #[test]
    fn unusable_places_are_skipped() {
        let mut h = h(&[1, 2, 3]);
        assert_eq!(h.back(|p| *p != 2), Some(1));
        assert_eq!(h.forward(|p| *p != 2), Some(3));
    }

    #[test]
    fn closing_places_keeps_the_cursor_and_merges_neighbours() {
        let mut h = h(&[1, 2, 1, 3]);
        h.retain(|p| *p != 2);
        assert_eq!(h.current(), Some(&3));
        assert_eq!(h.back(|_| true), Some(1));
        assert_eq!(h.back(|_| true), None, "1, 2, 1 became a single 1");
    }

    #[test]
    fn the_history_is_bounded() {
        let mut h = History::default();
        for i in 0..(HISTORY_LIMIT as u32 + 20) {
            h.visit(i);
        }
        let mut n = 0;
        while h.back(|_| true).is_some() {
            n += 1;
        }
        assert_eq!(n, HISTORY_LIMIT - 1);
    }
}
