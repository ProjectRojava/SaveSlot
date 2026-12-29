//! Search over the loaded models (NAV-1…NAV-5): fuzzy object names with camel-hump and
//! underscore-segment matching, ranking, and a scan over view/routine/trigger sources. Pure and
//! in memory; the UI feeds it the models it has and shows the hits.

use std::ops::Range;

use crate::tree::ParsedFilter;
use crate::types::{DatabaseModel, ObjectId, ObjectKind};

/// One searchable object.
#[derive(Debug, Clone)]
pub struct SearchEntry {
    pub id: ObjectId,
    pub database: String,
    /// Empty for database-level objects.
    pub schema: String,
    pub name: String,
    pub kind: ObjectKind,
    pub comment: Option<String>,
    source: Option<String>,
}

impl SearchEntry {
    /// `schema.name` (just the name for database-level objects).
    pub fn qualified(&self) -> String {
        if self.schema.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }
}

/// What the ranking knows about the user.
#[derive(Debug, Default, Clone, Copy)]
pub struct Boosts<'a> {
    pub favorites: Option<&'a std::collections::HashSet<ObjectId>>,
    /// Most recently opened first.
    pub recent: &'a [ObjectId],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Index into [`SearchIndex::entries`].
    pub entry: usize,
    pub score: i32,
    /// Byte ranges of the matched parts of the name, for highlighting.
    pub highlight: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceHit {
    pub entry: usize,
    /// 1-based.
    pub line: usize,
    pub text: String,
    /// Byte range of the match inside `text`.
    pub range: Range<usize>,
}

#[derive(Debug, Default)]
pub struct SearchIndex {
    entries: Vec<SearchEntry>,
}

/// Start of a name segment: first character, after `_`, `-`, a space, a dot or a slash, and a capital
/// after a lowercase letter or digit (a camel hump).
fn segment_starts(name: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    for (i, c) in name.char_indices() {
        let start = match prev {
            None => true,
            Some('_' | '-' | ' ' | '.' | '/') => c.is_alphanumeric(),
            Some(p) => c.is_uppercase() && (p.is_lowercase() || p.is_ascii_digit()),
        };
        if start {
            out.push(i);
        }
        prev = Some(c);
    }
    out
}

fn eq_ci(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Match `query` against `name`. The tiers, best first: the whole name (ignoring case), a prefix,
/// a word of the name, any substring, the query parts as prefixes of successive segments
/// (`ord_it` → `order_items`, `oi` → `OrderItem`), and finally the query's letters in order (`ordit` → `order_items`, `usr` → `users`). Of a word that
/// they are in they have the first one, or a short query would be in every longer sentence.
pub fn fuzzy_match(name: &str, query: &str) -> Option<(i32, Vec<Range<usize>>)> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return None;
    }
    let n: Vec<(usize, char)> = name.char_indices().collect();
    if n.len() < q.len() {
        return None;
    }
    let end_of = |i: usize| n.get(i + 1).map_or(name.len(), |(b, _)| *b);
    let range = |from: usize, to: usize| n[from].0..end_of(to);
    let starts_with_at = |at: usize| -> bool {
        at + q.len() <= n.len() && q.iter().zip(&n[at..]).all(|(a, (_, b))| eq_ci(*a, *b))
    };
    if n.len() == q.len() && starts_with_at(0) {
        return Some((1000, std::iter::once(0..name.len()).collect()));
    }
    if starts_with_at(0) {
        return Some((
            800 - (n.len() - q.len()).min(100) as i32,
            vec![range(0, q.len() - 1)],
        ));
    }
    // Segment prefixes: split the query at `_`, spaces and capitals into parts, each the start of a
    // later segment, in order.
    let seg: Vec<usize> = segment_starts(name)
        .into_iter()
        .filter_map(|b| n.iter().position(|(i, _)| *i == b))
        .collect();
    if let Some(&at) = seg.iter().find(|&&s| starts_with_at(s)) {
        return Some((
            700 - (n.len() - q.len()).min(100) as i32,
            vec![range(at, at + q.len() - 1)],
        ));
    }
    if let Some(at) = (0..n.len()).find(|&i| starts_with_at(i)) {
        return Some((
            300 - (n.len() - q.len()).min(100) as i32,
            vec![range(at, at + q.len() - 1)],
        ));
    }
    let mut parts: Vec<Vec<char>> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    for (k, &c) in q.iter().enumerate() {
        if c == '_' || c == '-' || c == '.' {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
        } else {
            if c.is_uppercase() && k > 0 && !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    if parts.len() > 1 || q.iter().any(|c| matches!(c, '_' | '-' | '.')) {
        let mut hl = Vec::new();
        let mut from_seg = 0;
        let mut ok = true;
        let mut gaps = 0;
        for part in &parts {
            let found = seg.iter().enumerate().skip(from_seg).find(|(_, s)| {
                part.iter()
                    .enumerate()
                    .all(|(k, c)| n.get(**s + k).is_some_and(|(_, b)| eq_ci(*c, *b)))
            });
            match found {
                Some((si, s)) => {
                    gaps += si - from_seg;
                    hl.push(range(*s, *s + part.len() - 1));
                    from_seg = si + 1;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Some((
                600 - 20 * gaps as i32 - (n.len() - q.len()).min(60) as i32,
                hl,
            ));
        }
    }
    let letters: Vec<char> = n.iter().map(|(_, c)| *c).collect();
    let mut hl: Vec<Range<usize>> = Vec::new();
    let mut score = 100;
    let mut last: Option<usize> = None;
    for found in letters_in_order(&letters, &q, &seg)? {
        if last.is_some_and(|l| l + 1 == found) {
            score += 6;
            if let Some(r) = hl.last_mut() {
                r.end = end_of(found);
            }
        } else {
            if seg.contains(&found) {
                score += 8;
            }
            hl.push(range(found, found));
        }
        last = Some(found);
    }
    Some((score - (n.len() - q.len()).min(60) as i32, hl))
}

/// Where the letters of `q` are in `name`, in order. A letter is the first of a segment, or in the
/// segment of the letter before it.
fn letters_in_order(name: &[char], q: &[char], seg: &[usize]) -> Option<Vec<usize>> {
    let mut places: Vec<usize> = Vec::with_capacity(q.len());
    let mut from = 0;
    // The letter and place that lead nowhere, so that no way is tried twice.
    let mut dead = vec![false; q.len() * name.len()];
    while places.len() < q.len() {
        let k = places.len();
        let last = places.last().copied();
        let fits = |i: usize| {
            let same_segment = last.is_some_and(|l| !seg.iter().any(|&s| s > l && s <= i));
            eq_ci(q[k], name[i]) && !dead[k * name.len() + i] && (same_segment || seg.contains(&i))
        };
        match (from..name.len()).find(|&i| fits(i)) {
            Some(i) => {
                places.push(i);
                from = i + 1;
            }
            None => {
                let i = places.pop()?;
                dead[(k - 1) * name.len() + i] = true;
                from = i + 1;
            }
        }
    }
    Some(places)
}

impl SearchIndex {
    /// Index every object of the given databases (database-level objects included).
    pub fn build<'a>(dbs: impl IntoIterator<Item = &'a DatabaseModel>) -> Self {
        let mut entries = Vec::new();
        for db in dbs {
            for s in &db.schemas {
                for o in &s.objects {
                    entries.push(SearchEntry {
                        id: o.meta.id.clone(),
                        database: db.name.clone(),
                        schema: s.name.clone(),
                        name: o.meta.name.clone(),
                        kind: o.meta.kind,
                        comment: o.meta.comment.clone(),
                        source: o.source().map(str::to_owned),
                    });
                }
            }
            for o in &db.shared {
                entries.push(SearchEntry {
                    id: o.meta.id.clone(),
                    database: db.name.clone(),
                    schema: String::new(),
                    name: o.meta.name.clone(),
                    kind: o.meta.kind,
                    comment: o.meta.comment.clone(),
                    source: None,
                });
            }
        }
        SearchIndex { entries }
    }

    pub fn entries(&self) -> &[SearchEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Objects matching `query`, best first. `kind:view orders` limits the kinds; `schema.name`
    /// matches the schema and the name separately. Exact beats prefix beats segment beats fuzzy;
    /// favorites and recently opened objects are lifted within a tier.
    pub fn search(&self, query: &str, boosts: Boosts<'_>, limit: usize) -> Vec<Hit> {
        let f = ParsedFilter::parse(query);
        let text = f.text.trim();
        if text.is_empty() && f.kind_word.is_none() {
            return Vec::new();
        }
        let (schema_q, name_q) = match text.split_once('.') {
            Some((s, n)) if !s.is_empty() => (Some(s), n),
            _ => (None, text),
        };
        let mut hits: Vec<Hit> = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if !f.kind_matches(e.kind) {
                continue;
            }
            let mut score = 0;
            let mut highlight = Vec::new();
            if let Some(sq) = schema_q {
                match fuzzy_match(&e.schema, sq) {
                    Some((s, _)) => score += s / 4,
                    None => continue,
                }
            }
            if name_q.is_empty() {
                score += 1;
            } else {
                match fuzzy_match(&e.name, name_q) {
                    Some((s, h)) => {
                        score += s;
                        highlight = h;
                    }
                    None => continue,
                }
            }
            if boosts.favorites.is_some_and(|fav| fav.contains(&e.id)) {
                score += 60;
            }
            if let Some(r) = boosts.recent.iter().position(|x| *x == e.id) {
                score += 40 - r.min(39) as i32;
            }
            hits.push(Hit {
                entry: i,
                score,
                highlight,
            });
        }
        hits.sort_by(|a, b| {
            b.score.cmp(&a.score).then_with(|| {
                let (x, y) = (&self.entries[a.entry], &self.entries[b.entry]);
                (x.name.len(), &x.schema, &x.name).cmp(&(y.name.len(), &y.schema, &y.name))
            })
        });
        hits.truncate(limit);
        hits
    }

    /// How many objects have source text to search (the rest were read at a level without it).
    pub fn searchable_sources(&self) -> usize {
        self.entries.iter().filter(|e| e.source.is_some()).count()
    }

    /// Lines of view, routine and trigger bodies containing `needle` (ignoring case), at most
    /// `limit`, objects in index order and lines in text order. A scan, not an inverted index: it
    /// stays well under a frame for the roadmap's 7,000 bodies (`large_model` test).
    pub fn search_sources(&self, needle: &str, limit: usize) -> Vec<SourceHit> {
        let needle = needle.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let n = needle.to_lowercase();
        let mut out = Vec::new();
        'entries: for (i, e) in self.entries.iter().enumerate() {
            let Some(src) = &e.source else { continue };
            for (ln, line) in src.lines().enumerate() {
                let lower = line.to_lowercase();
                // Lowercasing can move byte offsets for exotic characters; keep the match only when
                // the offsets still line up with the original line.
                if let Some(at) = lower.find(&n)
                    && lower.len() == line.len()
                    && line.is_char_boundary(at)
                    && line.is_char_boundary(at + n.len())
                {
                    out.push(SourceHit {
                        entry: i,
                        line: ln + 1,
                        text: line.to_owned(),
                        range: at..at + n.len(),
                    });
                    if out.len() >= limit {
                        break 'entries;
                    }
                }
            }
        }
        out
    }
}
