# Seeded MySQL

A MySQL 8.4 image with a small online shop baked into it, for trying SaveSlot by hand. All data is
synthetic, and every build holds the same rows. It is the MySQL counterpart of
[the seeded PostgreSQL image](../seed/README.md).

**Throwaway only.** The passwords are public. Keep it on localhost and never put real data in it.

## Start and stop

```bash
docker compose -f dev/docker-compose.yml --profile seeded up -d --wait mysql-seeded
```

```bash
docker compose -f dev/docker-compose.yml --profile seeded rm -sf mysql-seeded
```

The second command removes the container. There is no volume, so the next start is the original data
again; this is also how to undo your own changes. After editing `sql/`, add `--build` to the first
command (building takes about a minute and a half). Without Compose:
`docker build -t saveslot-seeded-mysql dev/seed-mysql`, then
`docker run -d -p 127.0.0.1:33306:3306 saveslot-seeded-mysql`.

## Connect

| | |
|---|---|
| URL | `mysql://saveslot:saveslot@localhost:33306/shop` |
| Limited login | user `seed_readonly`, password `readonly` |
| Root | user `root`, password `root` |

In SaveSlot, make a new MySQL connection with host `localhost`, port `33306`, database `shop`, user
and password `saveslot`. Leave TLS on its default (prefer): the server has a self-signed
certificate, and SaveSlot will not send this password over an unencrypted link.

`saveslot` has every privilege. `seed_readonly` can read `support` directly and `shop` through the
role `shop_reader`.

## What is in it

| Database | Contents | Good for trying |
|---|---|---|
| `shop` | customers (20,000), orders (100,000), order lines (about 250,000), products, payments, reviews, stock | foreign-key navigation, composite keys, `ENUM`, `SET`, JSON, a generated column, full-text and spatial columns, views, a function, a procedure |
| `analytics` | 1,000,000 events in four quarterly partitions | paging, sorting and filtering a big table, export, cancel |
| `hr` | departments and employees with managers | self-references, a cycle between two tables |
| `support` | tickets and messages | a foreign key into another database, long text, `BLOB` |
| `audit` | price changes written by a trigger (update a product's price) | triggers |
| `legacy` | a table without a key, one with only a unique key, awkward names, a MyISAM table | what can and cannot be edited, quoting, a table without transactions |
| `demo` | `type_zoo`: ordinary, edge, all-NULL and very large values | how every type displays, edits and exports |

The automated tests do not use this server; theirs are in [dev/mysql](../mysql/README.md).
