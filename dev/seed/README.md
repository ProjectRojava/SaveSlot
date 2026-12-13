# Seeded PostgreSQL

A PostgreSQL 18 image with a small online shop baked into it, for trying SaveSlot by hand and for
automated tests. All data is synthetic, and every build holds the same rows.

**Throwaway only.** The passwords are public. Keep it on localhost and never put real data in it.

## Start and stop

```bash
docker compose -f dev/docker-compose.yml --profile seeded up -d --wait postgres-seeded
```

```bash
docker compose -f dev/docker-compose.yml --profile seeded rm -sf postgres-seeded
```

The second command removes the container. There is no volume, so the next start is the original data
again; this is also how to undo your own changes. After editing `sql/`, add `--build` to the first
command. Without Compose: `docker build -t saveslot-seeded-postgres dev/seed`, then
`docker run -d -p 127.0.0.1:54323:5432 saveslot-seeded-postgres`.

## Connect

| | |
|---|---|
| URL | `postgresql://saveslot:saveslot@localhost:54323/shopdb` |
| Limited login | user `seed_readonly`, password `readonly` |

In SaveSlot, make a new PostgreSQL connection with host `localhost`, port `54323`, database `shopdb`,
user and password `saveslot`, and TLS off (the server has none).

`saveslot` is a superuser. `seed_readonly` can read `shop` and `support` only, and sees only tickets
that are not closed.

## What is in it

| Schema | Contents | Good for trying |
|---|---|---|
| `shop` | customers (20,000), orders (100,000), order lines (about 250,000), products, payments, reviews, stock | foreign-key navigation, composite keys, enums, domains, JSON, arrays, a generated column, views, a function, a procedure |
| `analytics` | 1,000,000 events in four quarterly partitions, a materialized view | paging, sorting and filtering a big table, export, cancel |
| `hr` | employees with managers, salary ranges | self-references, a cycle between two tables, an exclusion constraint, `hstore` |
| `support` | tickets and messages | row-level security, long text, intervals |
| `audit` | price changes written by a trigger (update a product's price) | triggers |
| `legacy` | a table without a key, one with only a unique key, awkward names | what can and cannot be edited, quoting |
| `demo` | `type_zoo`: ordinary, edge, all-NULL and very large values | how every type displays, edits and exports |

For more rows, build with `--build-arg SEED_SCALE=10` (customers, orders, addresses and events grow;
the tests expect the default of 1).

## Automated tests

```bash
export SAVESLOT_TEST_SEED_URL=postgresql://saveslot:saveslot@localhost:54323/shopdb
```

```bash
cargo test -p saveslot-conformance --test seeded
```

The tests in `crates/saveslot-conformance/tests/seeded.rs` skip when the variable is unset. They only
read, so they can run while you use the database, but changes you make can fail their row counts:
recreate the container first. New tests should also leave the data as they found it.

Do not point `SAVESLOT_TEST_PG_URL` at this server; the other suites expect their own database and
fixtures.
