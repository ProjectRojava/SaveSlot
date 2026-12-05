#!/usr/bin/env bash
# The large-database fixture (phase 10.10): prints SQL that creates SCHEMAS schemas (`large_00` …)
# with TABLES tables of COLUMNS columns, VIEWS views and FUNCTIONS functions, with foreign keys
# between neighbouring tables (across schemas at schema borders). Works on PostgreSQL and
# CockroachDB (functions are `LANGUAGE sql`).
#
#   generate.sh [SCHEMAS TABLES COLUMNS VIEWS FUNCTIONS]    # the roadmap shape: 40 10000 20 5000 2000
#   generate.sh --drop [SCHEMAS]                            # SQL that removes it again
#
#   ./generate.sh | psql "$SAVESLOT_TEST_PG_URL" -q          # ~1-2 minutes on PostgreSQL
#   ./generate.sh 4 400 20 200 80 | psql "$SAVESLOT_TEST_CRDB_URL" -q   # CockroachDB: use a small shape
#
# Objects are named `large_NN` / `t_NN_NNNNN` / `v_…` / `f_…`; nothing else is touched.
set -euo pipefail

if [[ "${1:-}" == "--drop" ]]; then
  awk -v s="${2:-40}" 'BEGIN { for (i = 0; i < s; i++) printf "DROP SCHEMA IF EXISTS large_%02d CASCADE;\n", i }'
  exit 0
fi

awk -v schemas="${1:-40}" -v tables="${2:-10000}" -v cols="${3:-20}" -v views="${4:-5000}" -v funcs="${5:-2000}" '
function per(total, s) { return int(total / schemas) + ((s < total % schemas) ? 1 : 0) }
BEGIN {
  prev = ""
  for (s = 0; s < schemas; s++) {
    sch = sprintf("large_%02d", s)
    printf "DROP SCHEMA IF EXISTS %s CASCADE;\nCREATE SCHEMA %s;\n", sch, sch
    nt = per(tables, s)
    for (t = 0; t < nt; t++) {
      name = sprintf("%s.t_%02d_%05d", sch, s, t)
      def = "id BIGINT PRIMARY KEY"
      for (c = 1; c < cols; c++) def = def sprintf(", col_%d %s", c, (c % 3 == 0) ? "TEXT" : "INTEGER")
      if (prev != "" && (t + s) % 3 == 0) def = def sprintf(", ref BIGINT REFERENCES %s (id)", prev)
      printf "CREATE TABLE %s (%s);\n", name, def
      prev = name
      if (t == 0) first[s] = name
    }
  }
  for (s = 0; s < schemas; s++) {
    sch = sprintf("large_%02d", s)
    for (v = 0; v < per(views, s); v++)
      printf "CREATE VIEW %s.v_%02d_%05d AS SELECT id, col_1, col_2 FROM %s;\n", sch, s, v, first[s]
    for (f = 0; f < per(funcs, s); f++)
      printf "CREATE FUNCTION %s.f_%02d_%05d(a INT) RETURNS INT LANGUAGE sql AS $$ SELECT a + %d $$;\n", sch, s, f, f
  }
}'
