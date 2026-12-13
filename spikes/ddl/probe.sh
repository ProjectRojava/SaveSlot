#!/usr/bin/env bash
# S26: how DDL behaves on PostgreSQL and CockroachDB. Needs the dev containers running
# (docker compose -f dev/docker-compose.yml up -d). Usage: ./probe.sh probes.sql [pg|crdb]
set -u
compose=(docker compose -f "$(dirname "$0")/../../dev/docker-compose.yml" exec -T postgres)
run() { # engine
  local url
  case "$1" in
    pg) url="postgresql://saveslot:saveslot@localhost:5432/saveslot" ;;
    crdb) url="postgresql://root@cockroach:26257/defaultdb?sslmode=disable" ;;
  esac
  "${compose[@]}" psql "$url" -X -a -v VERBOSITY=verbose 2>&1
}
for e in ${2:-pg crdb}; do echo "################ $e"; run "$e" < "$1"; done
