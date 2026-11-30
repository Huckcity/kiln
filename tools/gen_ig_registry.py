#!/usr/bin/env python3
"""Generate crates/kiln-cli/data/ig-registry.tsv (canonical -> npm package id) from
FHIR/ig-registry fhir-ig-list.json."""
import json, sys
d = json.load(open(sys.argv[1]))
rows = {}
for g in d["guides"]:
    canon = (g.get("canonical") or "").rstrip("/"); npm = g.get("npm-name")
    if canon and npm:
        rows[canon] = npm
print("# canonical\tpackage — derived from https://github.com/FHIR/ig-registry (fhir-ig-list.json)")
for c in sorted(rows):
    print(f"{c}\t{rows[c]}")
