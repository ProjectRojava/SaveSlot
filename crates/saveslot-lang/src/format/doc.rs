//! A small Wadler-style layout engine: text, groups that are laid out flat when they fit the line,
//! indentation, and breaks that are a space (`Line`), nothing (`Soft`) or always a newline (`Hard`).

#[derive(Debug, Clone)]
pub(crate) enum Doc {
    Text(String),
    /// Text that may contain newlines and is never touched (block comments, dollar-quoted bodies).
    Verbatim(String),
    /// A space when flat, a newline when the enclosing group is broken.
    Line,
    /// Nothing when flat, a newline when broken.
    Soft,
    /// Like `Line`, but when the group is broken it only breaks if the next item would not fit
    /// (long lists of literals fill lines).
    FillLine,
    /// Always a newline; the enclosing groups break.
    Hard,
    Concat(Vec<Doc>),
    Indent(Box<Doc>),
    /// Laid out flat when it fits; `Some(true)` always broken, `Some(false)` never broken.
    Group(Box<Doc>, Option<bool>),
}

impl Doc {
    pub fn text(s: impl Into<String>) -> Doc {
        Doc::Text(s.into())
    }

    /// The width on one line, or `None` when the doc has a forced line break.
    pub fn flat_width(&self) -> Option<usize> {
        match self {
            Doc::Text(s) => Some(s.chars().count()),
            Doc::Verbatim(s) => (!s.contains('\n')).then(|| s.chars().count()),
            Doc::Line | Doc::FillLine => Some(1),
            Doc::Soft => Some(0),
            Doc::Hard => None,
            Doc::Concat(v) => v.iter().try_fold(0, |n, d| Some(n + d.flat_width()?)),
            Doc::Indent(d) | Doc::Group(d, _) => d.flat_width(),
        }
    }
}

type Item<'a> = (usize, bool, &'a Doc);

/// Lay out `doc` in lines of at most `width` columns where possible.
pub(crate) fn print(doc: &Doc, width: usize, indent: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut stack: Vec<Item> = vec![(0, false, doc)];
    let mut raw_tail = false;
    while let Some((ind, flat, d)) = stack.pop() {
        match d {
            Doc::Text(s) => {
                out.push_str(s);
                col += s.chars().count();
                raw_tail = false;
            }
            Doc::Verbatim(s) => {
                out.push_str(s);
                match s.rfind('\n') {
                    Some(i) => col = s[i + 1..].chars().count(),
                    None => col += s.chars().count(),
                }
                raw_tail = true;
            }
            Doc::FillLine
                if !flat
                    && fits(
                        width.saturating_sub(col + 1),
                        (ind, false, &Doc::Concat(Vec::new())),
                        &stack,
                    ) =>
            {
                out.push(' ');
                col += 1;
                raw_tail = false;
            }
            Doc::Line | Doc::Soft | Doc::FillLine if flat => {
                if matches!(d, Doc::Line | Doc::FillLine) {
                    out.push(' ');
                    col += 1;
                }
                raw_tail = false;
            }
            Doc::Line | Doc::Soft | Doc::FillLine | Doc::Hard => {
                if !raw_tail {
                    out.truncate(out.trim_end_matches(' ').len());
                }
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', ind));
                col = ind;
                raw_tail = false;
            }
            Doc::Concat(v) => stack.extend(v.iter().rev().map(|d| (ind, flat, d))),
            Doc::Indent(d) => stack.push((ind + indent, flat, d)),
            Doc::Group(d, force) => {
                let flat_here = match force {
                    Some(f) => !f,
                    None => flat || fits(width.saturating_sub(col), (ind, true, d), &stack),
                };
                stack.push((ind, flat_here, d));
            }
        }
    }
    out
}

/// Does `next` (flat) plus whatever follows it up to the next possible line break fit in `left`?
fn fits(left: usize, next: Item, rest: &[Item]) -> bool {
    let mut left = left as isize;
    let mut work: Vec<Item> = vec![next];
    let mut rest = rest.iter().rev();
    loop {
        let Some((ind, flat, d)) = work.pop().or_else(|| rest.next().copied()) else {
            return true;
        };
        if left < 0 {
            return false;
        }
        match d {
            Doc::Text(s) => left -= s.chars().count() as isize,
            Doc::Verbatim(s) => {
                if s.contains('\n') {
                    return false;
                }
                left -= s.chars().count() as isize;
            }
            Doc::Line | Doc::FillLine if flat => left -= 1,
            Doc::Soft if flat => {}
            Doc::Line | Doc::Soft | Doc::FillLine => return true,
            Doc::Hard => return !flat,
            Doc::Concat(v) => work.extend(v.iter().rev().map(|d| (ind, flat, d))),
            Doc::Indent(d) => work.push((ind, flat, d)),
            Doc::Group(d, force) => work.push((
                ind,
                flat && *force != Some(true) || *force == Some(false),
                d,
            )),
        }
    }
}
