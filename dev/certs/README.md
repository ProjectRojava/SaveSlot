# Dev certificates

Generated files in this directory are git-ignored. To create a CA and node/client certs for the
`secure` compose profile and for TLS spike S5:

```bash
docker run --rm -v "$PWD/dev/certs:/certs" cockroachdb/cockroach:latest cert create-ca --certs-dir=/certs --ca-key=/certs/ca.key
docker run --rm -v "$PWD/dev/certs:/certs" cockroachdb/cockroach:latest cert create-node localhost 127.0.0.1 cockroach-secure --certs-dir=/certs --ca-key=/certs/ca.key
docker run --rm -v "$PWD/dev/certs:/certs" cockroachdb/cockroach:latest cert create-client root --certs-dir=/certs --ca-key=/certs/ca.key
```

For PostgreSQL `verify-full`, create a self-signed CA and a server cert with `openssl` and mount
them into a postgres container with `ssl=on` (see ADR-003 spike S5 notes).
