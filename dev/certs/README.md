# Dev certificates

Generated files in this directory are git-ignored. Create a CA plus server/client certificates with:

```bash
./dev/certs/generate.sh
docker compose -f dev/docker-compose.yml --profile secure up -d --wait
```

This starts TLS-enabled PostgreSQL on `localhost:54321` (server certificate signed by `ca.crt`, user `saveslot`/`saveslot`)
and a secure CockroachDB node on `localhost:26259` (user `root`, client certificate `client.root.crt` / `client.root.key`).

| File | Use |
|---|---|
| `ca.crt` | CA for `verify-ca` / `verify-full` |
| `other-ca.crt` | an unrelated CA, to provoke a "certificate not trusted" error |
| `client.root.crt`, `client.root.key` | CockroachDB client-certificate login as `root` |

Example profile (PostgreSQL, `verify-full`):

```
postgresql://saveslot:saveslot@localhost:54321/saveslot?sslmode=verify-full&sslrootcert=dev/certs/ca.crt
```
