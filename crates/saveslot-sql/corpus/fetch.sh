#!/usr/bin/env bash
# Fetches a large SQL corpus into a directory outside the repository (Phase 11m). Nothing it
# downloads is committed: check the licences of each source before you fetch, then run
#
#   crates/saveslot-sql/corpus/fetch.sh ~/sql-corpus
#   SAVESLOT_SQL_CORPUS=~/sql-corpus cargo test -p saveslot-lang corpus -- --nocapture
#
# Sources are shallow clones, so the download is a few hundred MB at most. Edit SOURCES to add or
# drop repositories; every .sql file below the target directory becomes part of the corpus.
set -euo pipefail

dest="${1:?usage: fetch.sh <target-directory>}"
mkdir -p "$dest"

SOURCES=(
  "https://github.com/postgres/postgres.git src/test/regress/sql"   # PostgreSQL regression suite
  "https://github.com/cockroachdb/cockroach.git pkg/sql/logictest/testdata"  # CockroachDB logic tests (.sql-like)
  "https://github.com/sqlite/sqlite.git test"                       # SQLite test scripts
)

for entry in "${SOURCES[@]}"; do
  read -r url path _ <<<"$entry"
  name="$(basename "$url" .git)"
  if [[ -d "$dest/$name" ]]; then
    echo "skipping $name (already fetched)"
    continue
  fi
  git clone --depth 1 --filter=blob:none --sparse "$url" "$dest/$name"
  git -C "$dest/$name" sparse-checkout set "$path"
done

echo "fetched into $dest; $(find "$dest" -name '*.sql' | wc -l) .sql files"
