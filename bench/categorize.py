#!/usr/bin/env python3
"""Group judge failures by message pattern: JAVA-only (missed) vs KILN-only (extra)."""
import re, sys, collections
txt = open(sys.argv[1]).read()
missed = collections.Counter(); extra = collections.Counter(); ex = {}
def sig(m):
    m = re.sub(r"'[^']*'", "X", m); m = re.sub(r'"[^"]*"', "X", m)
    m = re.sub(r"https?://\S+", "U", m); m = re.sub(r"\d+", "N", m)
    return m[:110]
for block in txt.split("\n## ")[0:]:
    lines = block.strip().split("\n")
    head = lines[0]
    j = [l.split("|",1) for l in lines if l.strip().startswith("JAVA")]
    k = [l.split("|",1) for l in lines if l.strip().startswith("KILN")]
    jp = collections.Counter((a.strip()[6:].strip(), sig(b)) for a,b in j)
    kp = collections.Counter((a.strip()[6:].strip(), sig(b)) for a,b in k)
    jm = collections.Counter(sig(b) for a,b in j); km = collections.Counter(sig(b) for a,b in k)
    for s_, c in (jm - km).items(): missed[s_] += c; ex.setdefault(('m',s_), head)
    for s_, c in (km - jm).items(): extra[s_] += c; ex.setdefault(('e',s_), head)
n = int(sys.argv[2]) if len(sys.argv) > 2 else 25
print("=== MISSED (Java reports, Kiln does not)")
for s_, c in missed.most_common(n): print(f"{c:4} {s_}   [{ex[('m',s_)][:60]}]")
print("=== EXTRA (Kiln reports, Java does not)")
for s_, c in extra.most_common(n): print(f"{c:4} {s_}   [{ex[('e',s_)][:60]}]")
