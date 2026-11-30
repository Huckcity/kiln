"""Whitespace-insensitive search/replace helper for patching formatted source.
Whitespace in `old` and in the source is ignored entirely; trailing commas that
rustfmt adds before a closing bracket are tolerated."""
import re

def wsub(src, old, new, count=1):
    chars = [c for c in old if not c.isspace()]
    parts = []
    for c in chars:
        if c in ")]}":
            parts.append(r",?\s*" + re.escape(c))
        else:
            parts.append(re.escape(c))
    pat = r"\s*".join(parts)
    m = re.search(pat, src)
    if not m:
        raise AssertionError("pattern not found: " + old[:80])
    return src[:m.start()] + new + src[m.end():]
