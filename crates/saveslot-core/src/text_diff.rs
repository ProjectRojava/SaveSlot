//! Line and word diffing of two texts (Phase 14m, ADR-066), with the syntax classes a view colours
//! them by. Pure: no I/O, no UI. Every range is in bytes of its line and on character boundaries.

use std::ops::Range;
use std::time::{Duration, Instant};

use saveslot_sql::{TokenKind, is_reserved, tokenize};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use crate::row_diff::RowChange;

/// Two very different large texts make an exact diff slow; past this it becomes coarser.
const DEADLINE: Duration = Duration::from_secs(2);
/// Lines longer than this are highlighted as wholly changed rather than compared word by word.
const WORD_DIFF_LIMIT: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TokenClass {
    #[default]
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

/// A run of one line drawn one way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub range: Range<usize>,
    pub class: TokenClass,
    /// Differs from the other side.
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLine {
    pub text: String,
    /// In order, without gaps or overlaps, covering the line.
    pub segments: Vec<Segment>,
}

/// One aligned line: indexes into [`TextDiff::left`] and [`TextDiff::right`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinePair {
    pub change: RowChange,
    pub left: Option<usize>,
    pub right: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextDiff {
    /// The lines of each text: joined with `\n` they give it back exactly.
    pub left: Vec<TextLine>,
    pub right: Vec<TextLine>,
    pub rows: Vec<LinePair>,
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    }
}

/// Words, runs of white space, and single other characters.
fn words(line: &str) -> Vec<&str> {
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            0
        }
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = line.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        let next = chars.peek().copied();
        let end = next.map_or(line.len(), |(i, _)| i);
        if kind(c) == 0 || next.is_none_or(|(_, n)| kind(n) != kind(c)) {
            out.push(&line[start..end]);
            start = end;
        }
    }
    out
}

/// The byte ranges of each line that the syntax colours.
fn classes(text: &str, count: usize) -> Vec<Vec<(Range<usize>, TokenClass)>> {
    let mut out = vec![Vec::new(); count];
    let mut line = 0;
    let mut line_start = 0;
    for token in tokenize(text) {
        let class = match token.kind {
            TokenKind::Word if is_reserved(&text[token.range.clone()]) => TokenClass::Keyword,
            TokenKind::String | TokenKind::DollarString => TokenClass::String,
            TokenKind::Number => TokenClass::Number,
            TokenKind::LineComment | TokenKind::BlockComment => TokenClass::Comment,
            _ => TokenClass::Plain,
        };
        // A token may run over several lines.
        let mut at = token.range.start;
        for (i, part) in text[token.range.clone()].split('\n').enumerate() {
            if i > 0 {
                line += 1;
                line_start = at;
            }
            if class != TokenClass::Plain
                && !part.is_empty()
                && let Some(spans) = out.get_mut(line)
            {
                spans.push((at - line_start..at - line_start + part.len(), class));
            }
            at += part.len() + 1;
        }
    }
    out
}

/// Cuts the line wherever the class or the changed state changes.
fn segments(
    len: usize,
    classes: &[(Range<usize>, TokenClass)],
    changed: &[Range<usize>],
) -> Vec<Segment> {
    let mut cuts: Vec<usize> = [0, len]
        .into_iter()
        .chain(classes.iter().flat_map(|(r, _)| [r.start, r.end]))
        .chain(changed.iter().flat_map(|r| [r.start, r.end]))
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| Segment {
            range: w[0]..w[1],
            class: classes
                .iter()
                .find(|(r, _)| r.start <= w[0] && w[1] <= r.end)
                .map_or(TokenClass::Plain, |(_, c)| *c),
            changed: changed.iter().any(|r| r.start <= w[0] && w[1] <= r.end),
        })
        .collect()
}

/// Adds `range` to `out`, joining it to the one before when they touch.
fn push_range(out: &mut Vec<Range<usize>>, range: Range<usize>) {
    match out.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => out.push(range),
    }
}

/// The changed ranges of two lines that replace one another.
fn word_changes(a: &str, b: &str, deadline: Instant) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if a.len() > WORD_DIFF_LIMIT || b.len() > WORD_DIFF_LIMIT {
        return (
            std::iter::once(0..a.len()).collect(),
            std::iter::once(0..b.len()).collect(),
        );
    }
    let (a, b) = (words(a), words(b));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(deadline));
    let offsets = |w: &[&str]| {
        let mut at = 0;
        let mut out = vec![0];
        out.extend(w.iter().map(|s| {
            at += s.len();
            at
        }));
        out
    };
    let (ao, bo) = (offsets(&a), offsets(&b));
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for op in ops.iter().filter(|op| !matches!(op, DiffOp::Equal { .. })) {
        let (old, new) = (op.old_range(), op.new_range());
        if !old.is_empty() {
            push_range(&mut left, ao[old.start]..ao[old.end]);
        }
        if !new.is_empty() {
            push_range(&mut right, bo[new.start]..bo[new.end]);
        }
    }
    (left, right)
}

pub fn diff_text(left: &str, right: &str) -> TextDiff {
    let deadline = Instant::now() + DEADLINE;
    let (a, b) = (lines(left), lines(right));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(deadline));
    let (ac, bc) = (classes(left, a.len()), classes(right, b.len()));
    let mut changed_a = vec![Vec::new(); a.len()];
    let mut changed_b = vec![Vec::new(); b.len()];
    let mut rows = Vec::new();
    for op in ops {
        let (old, new) = (op.old_range(), op.new_range());
        let equal = matches!(op, DiffOp::Equal { .. });
        for k in 0..old.len().max(new.len()) {
            let l = (k < old.len()).then(|| old.start + k);
            let r = (k < new.len()).then(|| new.start + k);
            let change = match (l, r) {
                _ if equal => RowChange::Same,
                (Some(l), Some(r)) => {
                    (changed_a[l], changed_b[r]) = word_changes(a[l], b[r], deadline);
                    RowChange::Changed
                }
                (Some(_), None) => RowChange::Removed,
                _ => RowChange::Added,
            };
            rows.push(LinePair {
                change,
                left: l,
                right: r,
            });
        }
    }
    let build = |lines: Vec<&str>,
                 classes: Vec<Vec<(Range<usize>, TokenClass)>>,
                 changed: Vec<Vec<Range<usize>>>| {
        lines
            .into_iter()
            .zip(classes.into_iter().zip(changed))
            .map(|(text, (classes, changed))| TextLine {
                segments: segments(text.len(), &classes, &changed),
                text: text.to_owned(),
            })
            .collect()
    };
    TextDiff {
        left: build(a, ac, changed_a),
        right: build(b, bc, changed_b),
        rows,
    }
}

/// The unified layout: each run of differences shows its left lines, then its right lines. The
/// flag says the entry shows the row's left line.
pub fn unified(rows: &[LinePair]) -> Vec<(usize, bool)> {
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while let Some(row) = rows.get(i) {
        if row.change == RowChange::Same {
            out.push((i, true));
            i += 1;
            continue;
        }
        let end = rows[i..]
            .iter()
            .position(|r| r.change == RowChange::Same)
            .map_or(rows.len(), |n| i + n);
        out.extend(
            (i..end)
                .filter(|k| rows[*k].left.is_some())
                .map(|k| (k, true)),
        );
        out.extend(
            (i..end)
                .filter(|k| rows[*k].right.is_some())
                .map(|k| (k, false)),
        );
        i = end;
    }
    out
}

/// Where each run of differing rows starts: what next and previous difference step through.
pub fn hunk_starts(rows: &[LinePair]) -> Vec<usize> {
    let differs = |i: usize| rows.get(i).is_some_and(|r| r.change != RowChange::Same);
    (0..rows.len())
        .filter(|&i| differs(i) && (i == 0 || !differs(i - 1)))
        .collect()
}

/// What happened to a run of lines since the older text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineChange {
    Added,
    Modified,
    Deleted,
}

/// The runs of `current` that differ from `head`, line by line as `git diff` has it. Ranges are
/// bytes of `current`: whole lines without the last line end; empty, where lines were deleted.
pub fn line_changes(head: &str, current: &str) -> Vec<(Range<usize>, LineChange)> {
    let old: Vec<&str> = head.split_inclusive('\n').collect();
    let new: Vec<&str> = current.split_inclusive('\n').collect();
    let mut starts = vec![0];
    for line in &new {
        starts.push(starts.last().copied().unwrap_or(0) + line.len());
    }
    let at = |line: usize| starts.get(line).copied().unwrap_or(current.len());
    let lines = |from: usize, len: usize| {
        let (start, end) = (at(from), at(from + len));
        let text = current.get(start..end).unwrap_or_default();
        let text = text.strip_suffix('\n').unwrap_or(text);
        start..start + text.len()
    };
    let deadline = Some(Instant::now() + DEADLINE);
    capture_diff_slices_deadline(Algorithm::Myers, &old, &new, deadline)
        .into_iter()
        .filter_map(|op| match op {
            DiffOp::Equal { .. } => None,
            DiffOp::Insert {
                new_index, new_len, ..
            } => Some((lines(new_index, new_len), LineChange::Added)),
            DiffOp::Delete { new_index, .. } => {
                Some((at(new_index)..at(new_index), LineChange::Deleted))
            }
            DiffOp::Replace {
                new_index, new_len, ..
            } => Some((lines(new_index, new_len), LineChange::Modified)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The changes written as the headers of `git diff --unified=0`, without the old line numbers.
    fn headers(head: &str, current: &str) -> Vec<String> {
        line_changes(head, current)
            .into_iter()
            .map(|(range, change)| {
                let before = current.get(..range.start).expect("a boundary");
                let of = current.get(range.clone()).expect("a boundary");
                let count = of.matches('\n').count() + 1;
                match change {
                    LineChange::Deleted => format!("+{},0", before.split_inclusive('\n').count()),
                    _ => {
                        let first = before.matches('\n').count() + 1;
                        let kind = if change == LineChange::Added {
                            "a"
                        } else {
                            "m"
                        };
                        if count == 1 {
                            format!("{kind}+{first}")
                        } else {
                            format!("{kind}+{first},{count}")
                        }
                    }
                }
            })
            .collect()
    }

    /// `-a,b +c,d` as [`headers`] writes it.
    fn expected(git: &str) -> String {
        let (old, new) = git.split_once(' ').expect("two halves");
        if new.ends_with(",0") {
            new.to_owned()
        } else if old.ends_with(",0") {
            format!("a{new}")
        } else {
            format!("m{new}")
        }
    }

    #[test]
    fn markers_match_git_diff_unified_0() {
        // Headers printed by git 2.x with `--unified=0 --diff-algorithm=myers`.
        let cases: &[(&str, &str, &[&str])] = &[
            ("a\nb\nc\n", "x\nb\nc\n", &["-1 +1"]),
            ("a\nb\nc\n", "a\nb\nc\nd\ne\n", &["-3,0 +4,2"]),
            ("a\nb\n", "z\na\nb\n", &["-0,0 +1"]),
            ("a\nb\nc\n", "b\nc\n", &["-1 +0,0"]),
            ("a\nb\nc\n", "a\n", &["-2,2 +1,0"]),
            ("a\nb", "a\nb\n", &["-2 +2"]),
            ("a\nb", "a\nB", &["-2 +2"]),
            (
                "a\r\nb\r\nc\r\n",
                "a\r\nB\r\nc\r\nd\r\n",
                &["-2 +2", "-3,0 +4"],
            ),
            (
                "-- héllo\nSELECT 'ü';\n-- 漢字\n",
                "-- héllo\nSELECT 'ü😀';\nSELECT 1;\n-- 漢字\n",
                &["-2 +2,2"],
            ),
            (
                "1\n2\n3\n4\n5\n6\n7\n",
                "1\nTWO\n3\n4\n5\n7\n8\n",
                &["-2 +2", "-6 +5,0", "-7,0 +7"],
            ),
            ("", "a\nb\n", &["-0,0 +1,2"]),
            ("a\nb\n", "", &["-1,2 +0,0"]),
        ];
        for (head, current, git) in cases {
            let want: Vec<String> = git.iter().map(|h| expected(h)).collect();
            assert_eq!(headers(head, current), want, "{head:?} → {current:?}");
        }
        assert!(line_changes("a\n", "a\n").is_empty());
    }
    use proptest::prelude::*;

    fn changed(line: &TextLine) -> Vec<&str> {
        line.segments
            .iter()
            .filter(|s| s.changed)
            .map(|s| &line.text[s.range.clone()])
            .collect()
    }

    #[test]
    fn a_changed_line_marks_only_the_words_that_differ() {
        let d = diff_text("a\nid int not null,\nz", "a\nid bigint not null,\nz\nmore");
        assert_eq!(
            d.rows.iter().map(|r| r.change).collect::<Vec<_>>(),
            [
                RowChange::Same,
                RowChange::Changed,
                RowChange::Same,
                RowChange::Added
            ]
        );
        assert_eq!(changed(&d.left[1]), ["int"]);
        assert_eq!(changed(&d.right[1]), ["bigint"]);
        assert_eq!(hunk_starts(&d.rows), [1, 3]);
        assert_eq!(
            unified(&d.rows),
            [(0, true), (1, true), (1, false), (2, true), (3, false)]
        );
    }

    #[test]
    fn strings_and_comments_over_several_lines_are_coloured_on_each() {
        let text = "select 'a\nbé' -- c\nfrom t";
        let d = diff_text(text, text);
        let of = |i: usize, class| {
            let l: &TextLine = &d.left[i];
            l.segments
                .iter()
                .filter(|s| s.class == class)
                .map(|s| &l.text[s.range.clone()])
                .collect::<Vec<_>>()
        };
        assert_eq!(of(0, TokenClass::Keyword), ["select"]);
        assert_eq!(of(0, TokenClass::String), ["'a"]);
        assert_eq!(of(1, TokenClass::String), ["bé'"]);
        assert_eq!(of(1, TokenClass::Comment), ["-- c"]);
    }

    fn text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just("select".to_owned()),
                Just(" ".to_owned()),
                Just("\n".to_owned()),
                Just("\r".to_owned()),
                Just("'".to_owned()),
                Just("/*".to_owned()),
                Just("é字🙂".to_owned()),
                "[a-z0-9_(),;.]{0,4}",
            ],
            0..30,
        )
        .prop_map(|p| p.concat())
    }

    proptest! {
        #[test]
        fn lines_and_segments_give_both_texts_back(a in text(), b in text()) {
            let d = diff_text(&a, &b);
            for (input, lines) in [(&a, &d.left), (&b, &d.right)] {
                let joined: Vec<String> = lines
                    .iter()
                    // Slicing panics if a range splits a character.
                    .map(|l| l.segments.iter().map(|s| &l.text[s.range.clone()]).collect())
                    .collect();
                prop_assert_eq!(&joined.join("\n"), input);
            }
            let left: Vec<usize> = d.rows.iter().filter_map(|r| r.left).collect();
            let right: Vec<usize> = d.rows.iter().filter_map(|r| r.right).collect();
            prop_assert_eq!(left, (0..d.left.len()).collect::<Vec<_>>());
            prop_assert_eq!(right, (0..d.right.len()).collect::<Vec<_>>());
            for r in d.rows.iter().filter(|r| r.change == RowChange::Same) {
                prop_assert_eq!(
                    r.left.map(|i| &d.left[i].text),
                    r.right.map(|i| &d.right[i].text)
                );
            }
        }
    }
}
