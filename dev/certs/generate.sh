#!/usr/bin/env bash
# Generate dev-only certificates into dev/certs (git-ignored):
#   ca.crt/ca.key          the CA used by PostgreSQL (TLS) and CockroachDB (secure)
#   other-ca.crt           an unrelated CA, for "wrong CA" tests
#   server.crt/server.key  PostgreSQL server cert (SAN: localhost, 127.0.0.1)
#   node.crt/node.key      CockroachDB node cert (same SANs; CockroachDB expects these names)
#   client.root.crt/key    CockroachDB client cert for user `root`
set -euo pipefail
cd "$(dirname "$0")"
san="subjectAltName=DNS:localhost,DNS:cockroach-secure,IP:127.0.0.1,IP:::1"

openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=SaveSlot Dev CA" \
  -keyout ca.key -out ca.crt -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Some Other CA" \
  -keyout other-ca.key -out other-ca.crt 2>/dev/null

issue() { # name cn san eku
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$2" -keyout "$1.key" -out "$1.csr" 2>/dev/null
  printf "%s\nextendedKeyUsage=%s\nkeyUsage=digitalSignature,keyEncipherment\n" "$3" "$4" > "$1.ext"
  openssl x509 -req -in "$1.csr" -CA ca.crt -CAkey ca.key -CAcreateserial -days 3650 -extfile "$1.ext" -out "$1.crt" 2>/dev/null
  rm -f "$1.csr" "$1.ext"
}
issue server localhost "$san" serverAuth
cp server.crt node.crt; cp server.key node.key
issue client.root root "subjectAltName=DNS:root" clientAuth
# Private keys must not be group/world readable (CockroachDB insists).
chmod 600 *.key
echo "certificates written to $(pwd)"
