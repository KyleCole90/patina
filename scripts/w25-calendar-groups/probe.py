#!/usr/bin/env python3
"""Rails-only probe: probe.py SET RAILS_URL SEED_CMD DB RAILS_CONTAINER. Seeds once,
then for each case restores the DB, sends it to Rails and prints status,
location, body head and the changed-row count (what a port must match)."""
import os, re, sys
sys.argv = [sys.argv[0], sys.argv[1], sys.argv[2], sys.argv[2], *sys.argv[3:]]
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "notify-c", "diff.py")).read()
src = src[:src.index("ok = total = 0")]
exec(compile(src, "diff.py", "exec"))
s = seed()
cases = C.SETS[caseset](s)
if os.environ.get("ONLY"):
    cases = [c for c in cases if any(w in c.name for w in os.environ["ONLY"].split(","))]
snap = dump_db()
base = full_rows()
from collections import Counter
for c in cases:
    restore_db(snap)
    st, h, b = send(RAILS, s, c)
    rows_after = full_rows()
    ca, cb = Counter(base), Counter(rows_after)
    changed = sorted({l.split("|")[0] for l in list((cb - ca).elements()) + list((ca - cb).elements())})
    body = re.sub(r"\s+", " ", b)
    m = re.search(r"<title>(.*?)</title>", body)
    head = m.group(1) if m else body[:300]
    print(f"{c.name}: {st} {h.get('location','')} | {head[:300]} | tables {changed}")
    if os.environ.get("FULL") and c.name in os.environ["FULL"]:
        print(body[:4000])
