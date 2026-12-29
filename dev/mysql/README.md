# MySQL and MariaDB test servers

Used by the conformance suite and the `saveslot-mysql` tests (Phase 16). Every test that needs a
server reads one of these variables and skips itself when it is unset.

To try SaveSlot by hand against realistic data, use [the seeded MySQL image](../seed-mysql/README.md).

| Server | Port | Variable | URL |
|---|---|---|---|
| MySQL 8.4 | 33084 | `SAVESLOT_TEST_MYSQL_URL` | `mysql://saveslot:saveslot@localhost:33084/saveslot` |
| MySQL 8.4, TLS only | 33184 | `SAVESLOT_TEST_MYSQL_TLS_URL` | `mysql://saveslot:saveslot@localhost:33184/saveslot` |
| MariaDB 11.8 | 33118 | `SAVESLOT_TEST_MARIADB_URL` | `mariadb://saveslot:saveslot@localhost:33118/saveslot` |
| MariaDB 11.8, TLS only | 33218 | `SAVESLOT_TEST_MARIADB_TLS_URL` | `mariadb://saveslot:saveslot@localhost:33218/saveslot` |

The weekly matrix adds MySQL 8.0 (33080) and 9 (33090) and MariaDB 10.11 (33110) and
12.3 (33123), started with
`docker compose -f dev/docker-compose.yml --profile mysql-matrix up -d --wait`; point the
variables above at the port to test against one of them.

```bash
just db-up-mysql     # generates dev/certs if needed and starts the four servers
just test-mysql      # runs the conformance suite and the saveslot-mysql tests against them
```

The user `saveslot` has the password `saveslot` and owns the database `saveslot`; `root` has the
password `root`. The TLS servers use the server certificate from `dev/certs` (signed by
`dev/certs/ca.crt`, names `localhost`, `127.0.0.1`, `::1`) and refuse connections without TLS.
