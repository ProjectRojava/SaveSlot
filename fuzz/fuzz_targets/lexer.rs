#![no_main]
//! The lexer never panics and its tokens tile the input exactly.
use libfuzzer_sys::fuzz_target;
use saveslot_sql::tokenize;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let tokens = tokenize(text);
    let joined: String = tokens.iter().map(|t| &text[t.range.clone()]).collect();
    assert_eq!(joined, text);
});
