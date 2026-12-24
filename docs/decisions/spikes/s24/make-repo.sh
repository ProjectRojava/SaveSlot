#!/usr/bin/env bash
# The S24 fixture: a repository of 10,000 tracked SQL files in 100 folders, then 50 modified,
# 10 deleted, 5 staged, 20 untracked and 100 ignored files. Usage: make-repo.sh <new-folder>
set -euo pipefail
dir=${1:?usage: make-repo.sh <new-folder>}
[ -e "$dir" ] && { echo "$dir exists already" >&2; exit 1; }
mkdir -p "$dir"
cd "$dir"
git init -q -b main
git config user.email spike@example.invalid
git config user.name spike
printf '*.log\ntarget/\n' > .gitignore
for d in $(seq -w 0 99); do
  mkdir "m$d"
  for f in $(seq -w 0 99); do
    printf -- '-- file %s/%s\nSELECT * FROM t_%s WHERE id = %s;\n%.0s' "$d" "$f" "$d" "$f" 1 > "m$d/q$f.sql"
    for _ in 1 2 3 4 5 6 7 8; do echo "INSERT INTO t_$d VALUES ($f, 'padding padding padding padding');" >> "m$d/q$f.sql"; done
  done
done
git add -A
git commit -qm base
for i in $(seq -w 0 49); do echo "-- changed" >> "m$i/q01.sql"; done
for i in $(seq -w 00 09); do rm "m$i/q02.sql"; done
for i in $(seq -w 00 04); do echo "-- staged" >> "m$i/q03.sql"; git add "m$i/q03.sql"; done
for i in $(seq -w 00 19); do echo "SELECT 1;" > "m$i/new.sql"; done
for i in $(seq -w 0 99); do echo log > "m$i/run.log"; done
