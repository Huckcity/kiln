"""Whitespace-insensitive search/replace helper for patching formatted source."""
import re

def wsub(src, old, new, count=1):
    toks = old.split()
    pat = r"\s*".join(re.escape(t) for t in toks)
    # allow optional trailing commas inserted by rustfmt before closing brackets
    pat = pat.replace(r"\)", r",?\s*\)").replace(r"\}", r",?\s*\}")
    m = re.search(pat, src)
    if not m:
        raise AssertionError("pattern not found: " + old[:80])
    return src[:m.start()] + new + src[m.end():]
