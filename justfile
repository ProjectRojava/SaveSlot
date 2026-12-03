# Dev tasks. Requires docker + psql. Cockroach SQL goes through the postgres wire port.
compose := "docker compose -f dev/docker-compose.yml"
pg_url   := "postgresql://saveslot:saveslot@localhost:54320/saveslot"
crdb_url := "postgresql://root@localhost:26258/defaultdb?sslmode=disable"

db-up:
    {{compose}} up -d --wait

db-down:
    {{compose}} down -v

db-seed:
    for f in dev/fixtures/*.sql; do psql "{{pg_url}}" -v ON_ERROR_STOP=1 -q -f "$f"; done
    for f in dev/fixtures/crdb/*.sql; do psql "{{crdb_url}}" -v ON_ERROR_STOP=1 -q -f "$f"; done

test-int:
    SAVESLOT_TEST_PG_URL="{{pg_url}}" SAVESLOT_TEST_CRDB_URL="{{crdb_url}}" cargo test -p saveslot-pg
