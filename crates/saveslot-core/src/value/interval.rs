//! Intervals in `IntervalStyle = postgres` (design §6.5): `1 year 2 mons -3 days +04:05:06.5`.
//! Both PostgreSQL and CockroachDB keep months, days and microseconds apart, and so does this.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Interval {
    pub months: i32,
    pub days: i32,
    pub micros: i64,
}

pub(super) fn parse(text: &str) -> Option<Interval> {
    let mut iv = Interval::default();
    let mut words = text.split(' ').peekable();
    let mut seen_any = false;
    while let Some(word) = words.next() {
        seen_any = true;
        if word.contains(':') {
            // The time part comes last.
            if words.peek().is_some() {
                return None;
            }
            iv.micros = time_part(word)?;
            continue;
        }
        let n: i32 = signed(word)?;
        match words.next()? {
            "year" | "years" => iv.months = iv.months.checked_add(n.checked_mul(12)?)?,
            "mon" | "mons" | "month" | "months" => iv.months = iv.months.checked_add(n)?,
            "day" | "days" => iv.days = n,
            _ => return None,
        }
    }
    seen_any.then_some(iv)
}

fn signed<T: std::str::FromStr>(word: &str) -> Option<T> {
    let digits = word.strip_prefix(['-', '+']).unwrap_or(word);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.strip_prefix('+').unwrap_or(word).parse().ok()
}

/// `[+-]H+:MM:SS[.f{1,6}]`; hours are not bounded to 24.
fn time_part(word: &str) -> Option<i64> {
    let (negative, rest) = match word.as_bytes().first()? {
        b'-' => (true, word.get(1..)?),
        b'+' => (false, word.get(1..)?),
        _ => (false, word),
    };
    let (hms, frac) = rest.split_once('.').unwrap_or((rest, ""));
    let mut parts = hms.splitn(3, ':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if h.len() < 2 || m.len() != 2 || s.len() != 2 || frac.len() > 6 {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let frac_micros = if frac.is_empty() {
        0
    } else {
        num(frac)? * 10i64.pow(6 - frac.len() as u32)
    };
    let (m, s) = (num(m)?, num(s)?);
    if m >= 60 || s >= 60 {
        return None;
    }
    let total = num(h)?
        .checked_mul(3600)?
        .checked_add(m * 60 + s)?
        .checked_mul(1_000_000)?
        .checked_add(frac_micros)?;
    Some(if negative { -total } else { total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_style_intervals() {
        let iv = |months, days, micros| {
            Some(Interval {
                months,
                days,
                micros,
            })
        };
        assert_eq!(parse("1 day 02:03:04"), iv(0, 1, 7_384_000_000));
        assert_eq!(parse("1 year 2 mons"), iv(14, 0, 0));
        assert_eq!(parse("-1 days"), iv(0, -1, 0));
        assert_eq!(parse("1 mon -1 days +01:00:00"), iv(1, -1, 3_600_000_000));
        assert_eq!(parse("-00:00:01"), iv(0, 0, -1_000_000));
        assert_eq!(parse("00:00:00.5"), iv(0, 0, 500_000));
        assert_eq!(parse("100:00:00"), iv(0, 0, 360_000_000_000));
        assert_eq!(parse("-1 years -2 mons"), iv(-14, 0, 0));
        // DuckDB spells the month out.
        assert_eq!(parse("1 year 2 months"), iv(14, 0, 0));
        assert_eq!(
            parse("-1 month -3 days 04:05:06"),
            iv(-1, -3, 14_706_000_000)
        );
        for bad in [
            "",
            "1",
            "1 week",
            "P1D",
            "01:00:00 1 day",
            "1 day 1:00:00",
            "@ 1 day",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
