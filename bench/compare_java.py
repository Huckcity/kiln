#!/usr/bin/env python3
"""Compare Kiln's per-file error counts (kiln --output json) with the HL7 Java
validator's console output over the same folder.
Usage: compare_java.py java-output.txt kiln-output.json [-v]"""
import json, re, os, sys, collections
java, cur = {}, None
for line in open(sys.argv[1]):
    m = re.match(r'-- (\S+) -+', line)
    if m:
        cur = os.path.basename(m.group(1)); continue
    m = re.match(r'(?:\*FAILURE\*|Success): (\d+) errors', line)
    if m and cur:
        java[cur] = int(m.group(1)); cur = None
kiln = {os.path.basename(x['file']): x for x in json.load(open(sys.argv[2]))}
errs = lambda x: [i for i in x['outcome']['issue'] if i['severity'] in ('error', 'fatal')]
common = sorted(set(java) & set(kiln))
sv = sum(1 for f in common if (java[f] > 0) == (len(errs(kiln[f])) > 0))
sc = sum(1 for f in common if java[f] == len(errs(kiln[f])))
print(f"| Files | Same verdict | Same error count |\n|---|---|---|\n| {len(common)} | {100*sv/len(common):.1f}% | {100*sc/len(common):.1f}% |")
if '-v' in sys.argv:
    c = collections.Counter(); ex = {}
    for f in common:
        if java[f] == 0:
            for i in errs(kiln[f]):
                m = re.sub(r"\d+", "N", re.sub(r"'[^']*'", "X", i['details']['text']))[:110]
                c[m] += 1; ex.setdefault(m, (f, i.get('expression')))
    for m, n in c.most_common(20): print(n, m, ex[m])
    print("java-invalid, kiln-valid:", [f for f in common if java[f] > 0 and not errs(kiln[f])][:40])
