//! Find in grid (Phase 12i): which loaded cells match a search term, and stepping between them.
//! Matching is on the value's text, ignoring case; NULL never matches. Searching the whole table
//! instead is a filter, [`crate::filter::search_filter`].

/// A search term, lowered once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle(String);

impl Needle {
    /// `None` for an empty term, which finds nothing.
    pub fn new(term: &str) -> Option<Self> {
        (!term.is_empty()).then(|| Self(term.to_lowercase()))
    }

    pub fn matches(&self, cell: Option<&str>) -> bool {
        cell.is_some_and(|t| t.to_lowercase().contains(&self.0))
    }
}

/// The match to go to from the selected cell `from`: the first after it (or, with `forward` false,
/// the last before it), wrapping around. `matches` is in row-major order.
pub fn step(
    matches: &[(usize, usize)],
    from: Option<(usize, usize)>,
    forward: bool,
) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let Some(from) = from else {
        return Some(if forward { 0 } else { matches.len() - 1 });
    };
    if forward {
        Some(matches.iter().position(|m| *m > from).unwrap_or(0))
    } else {
        Some(
            matches
                .iter()
                .rposition(|m| *m < from)
                .unwrap_or(matches.len() - 1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_ignores_case_and_skips_null() {
        let n = Needle::new("ÄbC").unwrap();
        assert!(n.matches(Some("xxäBcxx")));
        assert!(!n.matches(Some("abc")));
        assert!(!n.matches(None));
        assert!(Needle::new("").is_none());
        let pct = Needle::new("50%").unwrap();
        assert!(pct.matches(Some("up 50% today")) && !pct.matches(Some("500")));
    }

    #[test]
    fn stepping_wraps_in_both_directions() {
        let m = [(0, 2), (3, 0), (3, 4), (9, 1)];
        assert_eq!(step(&m, None, true), Some(0));
        assert_eq!(step(&m, None, false), Some(3));
        assert_eq!(step(&m, Some((3, 0)), true), Some(2));
        assert_eq!(step(&m, Some((3, 1)), true), Some(2));
        assert_eq!(step(&m, Some((9, 1)), true), Some(0));
        assert_eq!(step(&m, Some((3, 0)), false), Some(0));
        assert_eq!(step(&m, Some((0, 2)), false), Some(3));
        assert_eq!(step(&[], Some((1, 1)), true), None);
    }
}
