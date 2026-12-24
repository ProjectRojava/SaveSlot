# Dev tasks. Requires docker + psql. Cockroach SQL goes through the postgres wire port.
compose := "docker compose -f dev/docker-compose.yml"
pg_url   := "postgresql://saveslot:saveslot@localhost:54320/saveslot"
crdb_url := "postgresql://root@localhost:26258/defaultdb?sslmode=disable"
postgis_url := "postgresql://saveslot:saveslot@localhost:54322/saveslot"

db-up:
    {{compose}} up -d --wait

# TLS PostgreSQL (54321) + secure CockroachDB (26259); generates dev certificates first.
db-up-secure:
    ./dev/certs/generate.sh
    {{compose}} --profile secure up -d --wait

# PostgreSQL with realistic baked-in data on 54323 (dev/seed/README.md).
db-up-seeded:
    {{compose}} --profile seeded up -d --wait --build postgres-seeded

test-seeded:
    SAVESLOT_TEST_SEED_URL="postgresql://saveslot:saveslot@localhost:54323/shopdb" \
    cargo test -p saveslot-conformance --test seeded

# MySQL 8.4 and MariaDB 11.8 (and their TLS twins) with the variables the tests read (dev/mysql/README.md).
db-up-mysql:
    ./dev/certs/generate.sh
    {{compose}} --profile secure up -d --wait mysql84 mariadb118 mysql84-tls mariadb118-tls

test-mysql:
    SAVESLOT_TEST_MYSQL_URL="mysql://saveslot:saveslot@localhost:33084/saveslot" \
    SAVESLOT_TEST_MYSQL_TLS_URL="mysql://saveslot:saveslot@localhost:33184/saveslot" \
    SAVESLOT_TEST_MARIADB_URL="mariadb://saveslot:saveslot@localhost:33118/saveslot" \
    SAVESLOT_TEST_MARIADB_TLS_URL="mariadb://saveslot:saveslot@localhost:33218/saveslot" \
    cargo test -p saveslot-conformance -p saveslot-mysql

db-down:
    {{compose}} --profile seeded --profile secure --profile mysql-matrix down -v

db-seed:
    for f in dev/fixtures/*.sql; do psql "{{pg_url}}" -v ON_ERROR_STOP=1 -q -f "$f"; done
    for f in dev/fixtures/crdb/*.sql; do psql "{{crdb_url}}" -v ON_ERROR_STOP=1 -q -f "$f"; done

test-int:
    SAVESLOT_TEST_PG_URL="{{pg_url}}" SAVESLOT_TEST_CRDB_URL="{{crdb_url}}" \
    SAVESLOT_TEST_POSTGIS_URL="{{postgis_url}}" \
    SAVESLOT_TEST_PG_TLS_URL="postgresql://saveslot:saveslot@localhost:54321/saveslot" \
    SAVESLOT_TEST_CRDB_TLS_URL="postgresql://root@localhost:26259/defaultdb" \
    cargo test -p saveslot-pg -p saveslot-app
