# Parser corpus

`known-unparsed.txt` is the allow-list of files that still leave syntax errors. Everything else in
the corpus must parse cleanly. `fetch.sh` downloads a large external corpus to a directory of your
choice; nothing it fetches is committed. The corpus tests are in
`crates/saveslot-lang/src/corpus_tests.rs`; the numbers are in `docs/metrics/parser.md`.
