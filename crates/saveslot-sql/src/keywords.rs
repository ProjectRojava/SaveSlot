//! Keyword classes the grammar needs to tell identifiers from clause keywords. Everything not
//! listed is an unreserved word and may be used as a name. PostgreSQL's lists; CockroachDB uses
//! the same ones for names (its extra keywords are all unreserved).

/// Lower-cased copy on the stack; no keyword is longer than 16 bytes.
fn lower(word: &str, buf: &mut [u8; 20]) -> Option<usize> {
    if word.len() > buf.len() || !word.is_ascii() {
        return None;
    }
    for (dst, src) in buf.iter_mut().zip(word.bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    Some(word.len())
}

fn with_lower(word: &str, f: impl FnOnce(&str) -> bool) -> bool {
    let mut buf = [0u8; 20];
    lower(word, &mut buf)
        .and_then(|n| std::str::from_utf8(&buf[..n]).ok())
        .is_some_and(f)
}

/// Reserved: cannot be a column, table or alias name, and ends an expression or a name list.
pub fn is_reserved(word: &str) -> bool {
    with_lower(word, |w| {
        matches!(
            w,
            "all"
                | "analyse"
                | "analyze"
                | "and"
                | "any"
                | "array"
                | "as"
                | "asc"
                | "asymmetric"
                | "both"
                | "case"
                | "cast"
                | "check"
                | "collate"
                | "column"
                | "constraint"
                | "create"
                | "current_catalog"
                | "current_date"
                | "current_role"
                | "current_time"
                | "current_timestamp"
                | "current_user"
                | "default"
                | "deferrable"
                | "desc"
                | "distinct"
                | "do"
                | "else"
                | "end"
                | "except"
                | "false"
                | "fetch"
                | "for"
                | "foreign"
                | "from"
                | "grant"
                | "group"
                | "having"
                | "in"
                | "initially"
                | "intersect"
                | "into"
                | "lateral"
                | "leading"
                | "limit"
                | "localtime"
                | "localtimestamp"
                | "not"
                | "null"
                | "offset"
                | "on"
                | "only"
                | "or"
                | "order"
                | "placing"
                | "primary"
                | "references"
                | "returning"
                | "select"
                | "session_user"
                | "some"
                | "symmetric"
                | "system_user"
                | "table"
                | "then"
                | "to"
                | "trailing"
                | "true"
                | "union"
                | "unique"
                | "user"
                | "using"
                | "variadic"
                | "when"
                | "where"
                | "window"
                | "with"
        )
    })
}

/// Reserved except as a function or type name (`JOIN`, `LEFT`, `IS`, `LIKE`, …): not usable as a
/// column or table name or a bare alias, but fine after `.` or as a function name.
pub fn is_type_func_name(word: &str) -> bool {
    with_lower(word, |w| {
        matches!(
            w,
            "authorization"
                | "binary"
                | "collation"
                | "concurrently"
                | "cross"
                | "current_schema"
                | "freeze"
                | "full"
                | "ilike"
                | "inner"
                | "is"
                | "isnull"
                | "join"
                | "left"
                | "like"
                | "natural"
                | "notnull"
                | "outer"
                | "overlaps"
                | "right"
                | "similar"
                | "tablesample"
                | "verbose"
        )
    })
}

/// Can this word stand where a column, table or alias name is expected?
pub fn is_name(word: &str) -> bool {
    !is_reserved(word) && !is_type_func_name(word)
}

/// `CURRENT_DATE` and friends: values written as keywords, without parentheses.
pub fn is_keyword_value(word: &str) -> bool {
    with_lower(word, |w| {
        matches!(
            w,
            "current_catalog"
                | "current_date"
                | "current_role"
                | "current_schema"
                | "current_time"
                | "current_timestamp"
                | "current_user"
                | "localtime"
                | "localtimestamp"
                | "session_user"
                | "system_user"
                | "user"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_are_case_insensitive_and_disjoint() {
        assert!(is_reserved("SELECT") && is_reserved("From") && !is_reserved("name"));
        assert!(is_type_func_name("LEFT") && !is_reserved("left"));
        assert!(is_name("status") && !is_name("from") && !is_name("join"));
        assert!(!is_reserved("a_very_long_identifier_name_here") && !is_reserved("é"));
    }
}
