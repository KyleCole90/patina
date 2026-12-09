#!/usr/bin/env python3
"""rows.py rails rust setup.json [filter]: cases.py's raw requests with a
public-schema row diff. Each case runs on Rails, then (DB restored) on Rust;
the rows each one added or changed are compared, ids and times masked."""
import os, re, sys
sys.path.insert(0, "/home/kyle/dev/canvas-lms/rust/scripts")
import gate_db
HERE = os.path.dirname(os.path.abspath(__file__))
src = open(os.path.join(HERE, "cases.py")).read().split("ok = bad = served = 0")[0]
ns = {"__file__": os.path.join(HERE, "cases.py")}
"""Rows compare with error_reports.backtrace masked (see drop_backtrace)."""
exec(compile(src, "cases.py", "exec"), ns)
DB = "canvas_test_4"; REDIS = 5
MASK = re.compile(r"hostname: \S+|request_id: \S+|hash: -?\d+|\d{4}-\d\d-\d\d[ T][\d:.+-]+|\b\d+\b|[0-9a-f]{8}-[0-9a-f-]{27}")
def drop_backtrace(cols, row):
    # Rust can't give a Ruby backtrace; `after_write` leaves it empty
    if "backtrace" not in cols.split(", "): return row
    f = row.split("\t"); f[cols.split(", ").index("backtrace")] = "<bt>"; return "\t".join(f)
def changed(before, after):
    out = {}
    for t, (cols, rows) in after.items():
        old = set(before.get(t, ("", []))[1])
        new = sorted(MASK.sub("#", drop_backtrace(cols, r)) for r in rows if r not in old)
        if new: out[t] = new
    return out
base = gate_db.snapshot(DB); seed = gate_db.tables(base)
after_cols = {}
ok = bad = 0
for label, pid, (ctype, body) in ns["CASES"]:
    if ns["flt"] not in label: continue
    ns["send"](ns["rails"], pid, ctype, body)
    ta = gate_db.tables(gate_db.snapshot(DB)); after_cols.update({t: c for t, (c, _) in ta.items()})
    a = changed(seed, ta); gate_db.restore(DB, base, REDIS)
    ns["send"](ns["rust"], pid, ctype, body)
    b = changed(seed, gate_db.tables(gate_db.snapshot(DB))); gate_db.restore(DB, base, REDIS)
    if a != b:
        bad += 1; print(f"DIFF {label}")
        for t in sorted(set(a) | set(b)):
            if a.get(t) == b.get(t): continue
            cols = after_cols.get(t, "").split(", ")
            for side, rows in (("rails", a.get(t, [])), ("rust", b.get(t, []))):
                for r in rows:
                    print(f"  {t} {side}: " + " | ".join(f"{c}={v[:3000] if c == "data" else v[:60]}" for c, v in zip(cols, r.split("\t"))))
    else:
        ok += 1; print(f"OK   {label} tables={sorted(a)}")
print(f"SUMMARY: {ok}/{ok + bad} row-identical")
