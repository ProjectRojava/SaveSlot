#!/usr/bin/env python3
"""Regenerate THIRD-PARTY-NOTICES.md: bundled assets plus every crate the saveslot binary links.

The list comes from `cargo metadata` for the binary's dependency tree (normal + build edges, no
dev-dependencies). It states each crate's declared SPDX license; `cargo deny check licenses` is
the gate that keeps the set compatible with AGPL-3.0.
"""
import glob, json, os, subprocess, sys

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked"], cwd=root))
pkgs = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
start = next(i for i, p in pkgs.items() if p["name"] == "saveslot-app")
seen, stack = set(), [start]
while stack:
    i = stack.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] in (None, "build") for k in d["dep_kinds"]):
            stack.append(d["pkg"])
rows = sorted({(pkgs[i]["name"], pkgs[i]["version"], pkgs[i].get("license") or "see crate")
               for i in seen if not pkgs[i]["name"].startswith("saveslot")})

lucide = ""
for f in glob.glob(os.path.expanduser("~/.cargo/registry/src/*/gpui-kit-assets-*/LICENSE-LUCIDE")):
    lucide = open(f).read().strip()
    break

out = ["# Third-party notices", "",
       "SaveSlot is licensed under AGPL-3.0-only. It bundles the following third-party material.", "",
       "## Icons: Lucide", "",
       "The interface icons come from [Lucide](https://lucide.dev), shipped through `gpui-kit-assets`. Lucide is licensed under the ISC license", ""]
out += ["```", lucide or "(license text: see gpui-kit-assets/LICENSE-LUCIDE)", "```", "",
        "## Rust crates", "",
        f"The build graph (all platforms) contains {len(rows)} third-party crates; a single platform's binary links a subset. Each crate's own license text is in its source package; "
        "the license below is the SPDX expression it declares.", "",
        "| Crate | Version | License |", "|---|---|---|"]
out += [f"| {n} | {v} | {l} |" for n, v, l in rows]
open(os.path.join(root, "THIRD-PARTY-NOTICES.md"), "w").write("\n".join(out) + "\n")
print(f"{len(rows)} crates")
