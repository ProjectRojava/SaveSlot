//! Shared integration-test helpers. Tests skip (with a message) when no database URL is set.

#![allow(dead_code)]

pub fn pg_url() -> Option<String> {
    url("SAVESLOT_TEST_PG_URL")
}

pub fn crdb_url() -> Option<String> {
    url("SAVESLOT_TEST_CRDB_URL")
}

fn url(var: &str) -> Option<String> {
    match std::env::var(var) {
        Ok(v) if !v.is_empty() => Some(v),
        _ => {
            eprintln!("SKIP: {var} is not set (run `just db-up` and export it)");
            None
        }
    }
}
