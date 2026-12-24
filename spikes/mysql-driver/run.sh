#!/usr/bin/env bash
# Usage: ./run.sh mysql_async|sqlx   (needs `just db-up-mysql`; root is used to create fixtures)
cd "$(dirname "$0")"
export SERVERS="mysql84=mysql://root:root@127.0.0.1:33084/saveslot,mariadb118=mysql://root:root@127.0.0.1:33118/saveslot,mysql84-tls=mysql://saveslot:saveslot@127.0.0.1:33184/saveslot,mariadb118-tls=mysql://saveslot:saveslot@127.0.0.1:33218/saveslot"
cargo run -q --bin "$1"
