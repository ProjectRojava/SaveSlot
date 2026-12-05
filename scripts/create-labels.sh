#!/usr/bin/env bash
# Create or update the issue labels listed in .github/labels.yml (idempotent). Needs `gh` and `python3`.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 - <<'PY' | while IFS=$'\t' read -r name color desc; do
import yaml
for l in yaml.safe_load(open(".github/labels.yml")):
    print(f"{l['name']}\t{l['color']}\t{l.get('description','')}")
PY
  gh label create "$name" --color "$color" --description "$desc" --force
done
