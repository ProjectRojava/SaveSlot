//! Routine signatures as the catalogs print them (`a integer, b text DEFAULT 1`, `SETOF t`,
//! `TABLE(x integer)`), reduced to what overload choice and result typing need.

use crate::ty::Ty;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ArgSig {
    pub ty: Ty,
    pub optional: bool,
    pub variadic: bool,
}

/// Commas outside parentheses, brackets and quotes.
pub(crate) fn split_top_level(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Words that start a multi-word type name, so `double precision` is a type, not a name and a type.
const TYPE_STARTERS: [&str; 7] = [
    "double",
    "character",
    "timestamp",
    "time",
    "bit",
    "national",
    "interval",
];
const TYPE_CONTINUATIONS: [&str; 6] = ["varying", "precision", "with", "without", "zone", "("];

/// The call signature: `OUT` parameters are not part of a call.
pub(crate) fn parse_arguments(arguments: &str) -> Vec<ArgSig> {
    let inner = arguments.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(inner);
    if inner.trim().is_empty() {
        return Vec::new();
    }
    split_top_level(inner)
        .into_iter()
        .filter_map(|item| {
            let mut text = item.trim();
            let lower = text.to_ascii_lowercase();
            let (text_end, optional) = match lower.find(" default ").or_else(|| lower.find(" = ")) {
                Some(i) => (i, true),
                None => (text.len(), false),
            };
            text = text[..text_end].trim();
            let mut variadic = false;
            loop {
                let lower = text.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix("in ") {
                    text = text[text.len() - rest.len()..].trim_start();
                } else if let Some(rest) = lower.strip_prefix("variadic ") {
                    variadic = true;
                    text = text[text.len() - rest.len()..].trim_start();
                } else if lower.starts_with("out ") || lower.starts_with("inout ") {
                    // INOUT is passed; OUT is not.
                    if let Some(rest) = lower.strip_prefix("inout ") {
                        text = text[text.len() - rest.len()..].trim_start();
                        break;
                    }
                    return None;
                } else {
                    break;
                }
            }
            Some(ArgSig {
                ty: type_of_argument(text),
                optional,
                variadic,
            })
        })
        .collect()
}

fn type_of_argument(text: &str) -> Ty {
    let Some((first, rest)) = text.split_once(char::is_whitespace) else {
        return Ty::from_type_name(text);
    };
    let rest = rest.trim_start();
    let starter = TYPE_STARTERS.contains(&first.to_ascii_lowercase().as_str());
    let continues = TYPE_CONTINUATIONS
        .iter()
        .any(|c| rest.to_ascii_lowercase().starts_with(c));
    if starter && continues {
        Ty::from_type_name(text)
    } else {
        Ty::from_type_name(rest)
    }
}

/// Can a call with `args` reach a routine with these parameters?
pub(crate) fn accepts(sigs: &[ArgSig], args: &[Ty]) -> bool {
    let variadic = sigs.last().is_some_and(|s| s.variadic);
    let required = sigs.iter().filter(|s| !s.optional && !s.variadic).count();
    if args.len() < required || (!variadic && args.len() > sigs.len()) {
        return false;
    }
    args.iter().enumerate().all(|(i, a)| {
        let sig = sigs.get(i).or(sigs.last());
        match sig.map(|s| &s.ty) {
            // A variadic array parameter takes its element type.
            Some(Ty::Array(elem)) if variadic && i + 1 >= sigs.len() => {
                a.compatible(elem) || a.compatible(&Ty::Array(elem.clone()))
            }
            Some(t) => a.compatible(t),
            None => true,
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Returns {
    Scalar(Ty),
    /// `SETOF t`: rows of a scalar type or of a table type (named as written).
    Set(String),
    Table(Vec<(String, Ty)>),
    Unknown,
}

pub(crate) fn parse_returns(returns: &str) -> Returns {
    let text = returns.trim();
    let lower = text.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("setof ") {
        return Returns::Set(text[text.len() - rest.len()..].trim().to_owned());
    }
    if lower.starts_with("table") {
        let inner = text[5..].trim();
        if let Some(inner) = inner.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            let columns = split_top_level(inner)
                .into_iter()
                .filter_map(|item| {
                    let (name, ty) = item.trim().split_once(char::is_whitespace)?;
                    Some((name.trim_matches('"').to_owned(), Ty::from_type_name(ty)))
                })
                .collect();
            return Returns::Table(columns);
        }
        return Returns::Unknown;
    }
    match lower.as_str() {
        "" | "void" | "trigger" | "record" | "event_trigger" => Returns::Unknown,
        _ => Returns::Scalar(Ty::from_type_name(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(arguments: &str) -> Vec<Ty> {
        parse_arguments(arguments)
            .into_iter()
            .map(|a| a.ty)
            .collect()
    }

    #[test]
    fn argument_lists_reduce_to_types() {
        assert_eq!(types(""), []);
        assert_eq!(types("integer, text"), [Ty::Int, Ty::Text]);
        assert_eq!(types("a integer, b character varying"), [Ty::Int, Ty::Text]);
        assert_eq!(
            types("p_when timestamp with time zone, double precision"),
            [Ty::TimestampTz, Ty::Float]
        );
        assert_eq!(types("time integer"), [Ty::Int]);
        assert_eq!(types("IN a integer, OUT b text"), [Ty::Int]);
        assert_eq!(types("numeric(10,2), text"), [Ty::Numeric, Ty::Text]);
        let sigs = parse_arguments("a integer, b text DEFAULT 'x', VARIADIC c integer[]");
        assert_eq!(
            sigs.iter()
                .map(|s| (s.optional, s.variadic))
                .collect::<Vec<_>>(),
            [(false, false), (true, false), (false, true)]
        );
    }

    #[test]
    fn calls_are_checked_against_signatures() {
        let sigs = parse_arguments("a integer, b text DEFAULT 'x'");
        assert!(accepts(&sigs, &[Ty::Int]));
        assert!(accepts(&sigs, &[Ty::Int, Ty::Text]));
        assert!(accepts(&sigs, &[Ty::Unknown, Ty::Unknown]));
        assert!(!accepts(&sigs, &[]));
        assert!(!accepts(&sigs, &[Ty::Int, Ty::Text, Ty::Int]));
        assert!(!accepts(&sigs, &[Ty::Uuid]));
        let variadic = parse_arguments("VARIADIC items integer[]");
        assert!(accepts(&variadic, &[]));
        assert!(accepts(&variadic, &[Ty::Int, Ty::Int, Ty::Int]));
        assert!(!accepts(&variadic, &[Ty::Uuid]));
    }

    #[test]
    fn return_types_are_parsed() {
        assert_eq!(parse_returns("integer"), Returns::Scalar(Ty::Int));
        assert_eq!(parse_returns("SETOF users"), Returns::Set("users".into()));
        assert_eq!(
            parse_returns("TABLE(id bigint, label text)"),
            Returns::Table(vec![("id".into(), Ty::Int), ("label".into(), Ty::Text)])
        );
        assert_eq!(parse_returns("void"), Returns::Unknown);
        assert_eq!(parse_returns("trigger"), Returns::Unknown);
    }
}
