//! The name of the file a configuration keeps its script in, from the configuration's own name.

/// Left for the number and `.sql` below the 255 bytes a file name may have.
const MAX_BYTES: usize = 200;

/// `name` as a file name, then the same with 2, 3 and so on, for when it is taken.
pub fn script_file_names(name: &str) -> impl Iterator<Item = String> + use<> {
    let stem = stem(name);
    (1u32..).map(move |n| match n {
        1 => format!("{stem}.sql"),
        n => format!("{stem}-{n}.sql"),
    })
}

/// A file name every system takes, as the folder may be shared.
fn stem(name: &str) -> String {
    let name = name.trim();
    let name = match name.char_indices().rev().nth(3) {
        Some((at, _)) if name[at..].eq_ignore_ascii_case(".sql") => &name[..at],
        _ => name,
    };
    let mut stem = String::new();
    for c in name.chars() {
        if stem.len() + c.len_utf8() > MAX_BYTES {
            break;
        }
        let refused = c.is_control() || "/\\:*?\"<>|".contains(c);
        stem.push(if refused { '-' } else { c });
    }
    let stem = stem.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if !stem.contains(char::is_alphanumeric) {
        return "script".into();
    }
    match is_device(stem) {
        true => format!("_{stem}"),
        false => stem.to_string(),
    }
}

/// Windows takes these for devices, with any ending.
fn is_device(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim_end();
    let base = base.to_ascii_uppercase();
    let numbered = |of: &str| {
        base.strip_prefix(of)
            .is_some_and(|n| n.len() == 1 && n != "0" && n.bytes().all(|b| b.is_ascii_digit()))
    };
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}
