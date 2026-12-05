//! Paging window math: which pages to fetch and which to evict (design §9.1).

use std::collections::BTreeSet;
use std::ops::Range;

pub const DEFAULT_PAGE_SIZE: usize = 500;
/// Pages kept on each side of the viewport.
pub const KEEP_PAGES: usize = 5;
pub const PREFETCH_PAGES: usize = 1;

pub fn page_of(row: usize, page_size: usize) -> usize {
    row / page_size
}

pub fn page_rows(page: usize, page_size: usize) -> Range<usize> {
    page * page_size..(page + 1) * page_size
}

/// Pages that should be loaded for the visible rows, ±`prefetch` pages, that are neither loaded
/// nor loading. `last_page` bounds the window once the end of the table is known.
pub fn pages_to_load(
    visible: Range<usize>,
    page_size: usize,
    prefetch: usize,
    last_page: Option<usize>,
    have: &BTreeSet<usize>,
) -> Vec<usize> {
    if visible.is_empty() && visible.start == 0 {
        return if have.contains(&0) { vec![] } else { vec![0] };
    }
    let first = page_of(visible.start, page_size).saturating_sub(prefetch);
    let mut last = page_of(visible.end.saturating_sub(1).max(visible.start), page_size) + prefetch;
    if let Some(l) = last_page {
        last = last.min(l);
    }
    (first..=last).filter(|p| !have.contains(p)).collect()
}

/// Pages farther than `keep` pages from the viewport's pages.
pub fn pages_to_evict(
    have: &BTreeSet<usize>,
    visible: Range<usize>,
    page_size: usize,
    keep: usize,
) -> Vec<usize> {
    let first = page_of(visible.start, page_size);
    let last = page_of(visible.end.saturating_sub(1).max(visible.start), page_size);
    have.iter()
        .copied()
        .filter(|p| *p + keep < first || *p > last + keep)
        .collect()
}

/// `1,501–2,000` style label for the status line.
pub fn format_range(rows: Range<usize>) -> String {
    format!(
        "{}–{}",
        group_digits(rows.start as i64 + 1),
        group_digits(rows.end as i64)
    )
}

pub fn group_digits(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[usize]) -> BTreeSet<usize> {
        v.iter().copied().collect()
    }

    #[test]
    fn first_view_loads_page_zero_and_prefetches_one() {
        assert_eq!(pages_to_load(0..30, 500, 1, None, &set(&[])), vec![0, 1]);
        assert_eq!(pages_to_load(0..0, 500, 1, None, &set(&[])), vec![0]);
        assert!(pages_to_load(0..0, 500, 1, None, &set(&[0])).is_empty());
    }

    #[test]
    fn middle_of_the_table_loads_neighbours_only() {
        // rows 250_000.. -> page 500; prefetch ±1
        assert_eq!(
            pages_to_load(250_000..250_030, 500, 1, None, &set(&[])),
            vec![499, 500, 501]
        );
        assert_eq!(
            pages_to_load(250_000..250_030, 500, 1, None, &set(&[499, 500])),
            vec![501]
        );
    }

    #[test]
    fn viewport_spanning_a_page_boundary_loads_both() {
        assert_eq!(pages_to_load(490..520, 500, 0, None, &set(&[])), vec![0, 1]);
    }

    #[test]
    fn last_page_bounds_the_window() {
        assert_eq!(
            pages_to_load(1_990..2_000, 500, 2, Some(3), &set(&[])),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn eviction_keeps_a_window_around_the_viewport() {
        let have = set(&[0, 1, 2, 10, 11, 12, 30]);
        assert_eq!(
            pages_to_evict(&have, 5_500..5_530, 500, 5),
            vec![0, 1, 2, 30]
        );
        assert!(pages_to_evict(&set(&[10, 11]), 5_500..5_530, 500, 5).is_empty());
    }

    #[test]
    fn labels() {
        assert_eq!(format_range(1500..2000), "1,501–2,000");
        assert_eq!(group_digits(12431), "12,431");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1_000_000), "1,000,000");
        assert_eq!(group_digits(-1234), "-1,234");
    }
}
