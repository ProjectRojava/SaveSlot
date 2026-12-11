//! Guessing how a delimited text file is written, from its first lines: the delimiter that splits
//! every line into the same number of fields, the quote character, and whether the first line is
//! a header. The wizard shows the guess and lets the user change it.

use saveslot_core::load::{Inferred, infer};

/// Delimiters tried, in order of preference when scores tie.
pub const DELIMITERS: &[char] = &[',', ';', '\t', '|'];

/// Lines looked at.
const LINES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvGuess {
    pub delimiter: char,
    pub quote: char,
    pub header: bool,
}

/// The guess for `sample` (the start of the file, decoded).
pub fn sniff(sample: &str) -> CsvGuess {
    let quote = guess_quote(sample);
    let lines: Vec<&str> = sample
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(LINES)
        .collect();
    // A last line cut by the sample's end would skew the counts.
    let lines = if lines.len() > 2 && !sample.ends_with('\n') {
        &lines[..lines.len() - 1]
    } else {
        &lines[..]
    };
    let delimiter = DELIMITERS
        .iter()
        .copied()
        .map(|d| {
            let counts: Vec<usize> = lines.iter().map(|l| count_outside(l, d, quote)).collect();
            let first = counts.first().copied().unwrap_or(0);
            let same = counts.iter().filter(|c| **c == first).count();
            // Prefer a delimiter every line has the same number of; then the most fields.
            (d, first > 0, same, first)
        })
        .filter(|(_, any, _, _)| *any)
        .max_by(|a, b| (a.2, a.3).cmp(&(b.2, b.3)).then(rank(b.0).cmp(&rank(a.0))))
        .map_or(',', |(d, ..)| d);
    let header = guess_header(lines, delimiter, quote);
    CsvGuess {
        delimiter,
        quote,
        header,
    }
}

fn rank(d: char) -> usize {
    DELIMITERS
        .iter()
        .position(|x| *x == d)
        .unwrap_or(usize::MAX)
}

/// `'` when fields open with it more often than with `"`.
fn guess_quote(sample: &str) -> char {
    let opens = |q: char| {
        let mut n = 0;
        let mut prev = '\n';
        for c in sample.chars() {
            if c == q && (prev == '\n' || DELIMITERS.contains(&prev)) {
                n += 1;
            }
            prev = c;
        }
        n
    };
    if opens('\'') > opens('"') { '\'' } else { '"' }
}

fn count_outside(line: &str, d: char, quote: char) -> usize {
    let mut inside = false;
    line.chars()
        .filter(|c| {
            if *c == quote {
                inside = !inside;
            }
            !inside && *c == d
        })
        .count()
}

fn split(line: &str, d: char, quote: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut inside = false;
    for c in line.chars() {
        if c == quote {
            inside = !inside;
        } else if c == d && !inside {
            out.push(String::new());
        } else if let Some(f) = out.last_mut() {
            f.push(c);
        }
    }
    out
}

/// A first line is a header unless one of its fields looks like data (a number, a date…) or
/// it repeats a name.
fn guess_header(lines: &[&str], d: char, quote: char) -> bool {
    let Some(first) = lines.first() else {
        return true;
    };
    let names = split(first, d, quote);
    let unique = {
        let mut seen = std::collections::HashSet::new();
        names.iter().all(|n| seen.insert(n.trim()))
    };
    let data_like = names
        .iter()
        .any(|n| !matches!(infer([Some(n.trim())]), Inferred::Text | Inferred::Unknown));
    unique && !data_like
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_quote_and_header_are_guessed() {
        let g = sniff("id;name;price\n1;\"Tea; green\";3,50\n2;Coffee;4,00\n");
        assert_eq!(
            g,
            CsvGuess {
                delimiter: ';',
                quote: '"',
                header: true
            }
        );
        assert_eq!(sniff("a\tb\n1\t2\n").delimiter, '\t');
        assert_eq!(sniff("a|b|c\n1|2|3\n").delimiter, '|');
        assert_eq!(sniff("a,b\n1,2\n").delimiter, ',');
        assert!(!sniff("1,2026-01-31,x\n2,2026-02-01,y\n").header);
        assert!(!sniff("x,x\n1,2\n").header, "repeated names are data");
        assert_eq!(sniff("'a b','c'\n'd','e'\n").quote, '\'');
        assert_eq!(sniff("").delimiter, ',');
        assert_eq!(sniff("just one column\nmore\n").delimiter, ',');
    }
}
