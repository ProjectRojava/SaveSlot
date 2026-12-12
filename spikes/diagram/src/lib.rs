//! Shared synthetic schema: 200 tables and 400 references.
pub const TABLES: usize = 200;
pub const EDGES: usize = 400;

pub fn columns(table: usize) -> usize {
    4 + table % 9
}

/// Each table references earlier ones (a few pairs point back, so there are cycles).
pub fn edges() -> Vec<(usize, usize)> {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let mut out = Vec::new();
    while out.len() < EDGES {
        let a = 1 + next(TABLES - 1);
        let b = next(a);
        out.push(if out.len() % 40 == 39 { (b, a) } else { (a, b) });
    }
    out
}
