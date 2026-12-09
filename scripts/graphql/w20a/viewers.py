#!/usr/bin/env python3
"""viewers.py rails rust setup.json variants.jsonl ops-regex: exec variants of
the matching ops as the seed's extra viewers (limited TA, observers)."""
import json, os, re, sys
sys.path.insert(0, "/home/kyle/dev/canvas-lms/rust/scripts")
from served import rust_served
sys.argv = sys.argv[:5] + [""]  # diff.py's argv shape
rails, rust, setup, vfile = sys.argv[1:5]
ops = re.compile(os.environ.get("OPS", "."))
S = json.load(open(setup)); X = json.load(open(setup.replace(".json", "_extra.json")))
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../exec/diff.py")).read()
ns = {"__name__": "x"}
exec(src.split("ok = bad = served = skipped = 0")[0], ns)
users = [("limited ta", X["limited_ta_pid"]), ("observer", X["observer_pid"]), ("lone observer", X["lone_observer_pid"])]
ok = bad = served = 0
for line in open(vfile):
    V = json.loads(line)
    if V["mutation"] or not ops.search(V["op"]): continue
    v = {}
    for n, ty in V["vars"]:
        if n in ns["FILL"]: v[n] = str(ns["FILL"][n])
        elif ty.endswith("!"): v = None; break
    if v is None: continue
    for who, pid in users:
        rs, rb, _ = ns["send"](rails, pid, V["op"], V["doc"], v)
        us, ub, uh = ns["send"](rust, pid, V["op"], V["doc"], v)
        by = rust_served(uh); served += bool(by)
        label = f"{V['op']} {V['kind']} {who} ({'rust' if by else 'rails'})"
        if rs != us or ns["norm"](rb) != ns["norm"](ub):
            bad += 1; print(f"DIFF {label}: {rs} vs {us}\n  rails {ns['norm'](rb)[:400]}\n  rust  {ns['norm'](ub)[:400]}")
        else:
            ok += 1; print(f"OK   {label} {rs} {ns['norm'](rb)[:100]}")
print(f"SUMMARY: {ok}/{ok + bad} identical, {served} served by Rust")
