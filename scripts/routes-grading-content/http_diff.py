#!/usr/bin/env python3
"""Gate 1 for routes-grading-content: reseeds, sends the same requests to
Rails and to Rust, diffs status, headers and JSON body (key order included),
then the DB rows each run wrote. Usage: http_diff.py RAILS_URL RUST_URL SEED_CMD DB GROUP"""
import json, subprocess, sys, urllib.error, urllib.request, urllib.parse
from importlib import import_module

rails, rust, seed_cmd, db, group = sys.argv[1:6]
HEADERS = ["content-type", "location", "cache-control", "pragma", "www-authenticate"]
cases_mod = import_module(f"cases_{group}")

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
OPENER = urllib.request.build_opener(NoRedirect)

def seed():
    return json.loads(subprocess.check_output(seed_cmd, shell=True, text=True).strip().splitlines()[-1])

def req(base, s, c):
    who, method, path, body = c[:4]
    extra = c[4] if len(c) > 4 else {}
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Forgery": "0"}
    if who and who.endswith("_session"): h["X-Canvas-Test-Pseudonym"] = str(s[who[:-8] + "_pseudonym"])
    elif who: h["Authorization"] = "Bearer " + s[who + "_token"]
    data = None
    if isinstance(body, dict):
        data = json.dumps(body).encode(); h["Content-Type"] = "application/json"
    elif isinstance(body, list):
        data = urllib.parse.urlencode(body).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    h.update(extra)
    try: r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e: r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def dump():
    out = {}
    for q in cases_mod.DB_QUERIES:
        out[q] = subprocess.check_output(["docker", "compose", "exec", "-T", "postgres", "psql", "-U", "postgres",
                                          "-d", db, "-tA", "-c", q], text=True).strip()
    return out

def run(base):
    s = seed()
    res = [(c, req(base, s, c)) for c in cases_mod.cases(s)]
    return res, dump()

a, adb = run(rails)
b, bdb = run(rust)
same = 0
for (c, ra), (_, rb) in zip(a, b):
    probs = [f"status {ra[0]} vs {rb[0]}"] if ra[0] != rb[0] else []
    probs += [f"{h}: {ra[1].get(h)!r} vs {rb[1].get(h)!r}" for h in HEADERS if ra[1].get(h) != rb[1].get(h)]
    if ra[2] != rb[2]:
        try: ja, jb = json.loads(ra[2]), json.loads(rb[2])
        except ValueError: ja, jb = ra[2], rb[2]
        ja = cases_mod.mask(ja) if hasattr(cases_mod, "mask") else ja
        jb = cases_mod.mask(jb) if hasattr(cases_mod, "mask") else jb
        if repr(ja) != repr(jb):
            if isinstance(ja, (str, bytes)) and isinstance(jb, (str, bytes)):
                import difflib
                ta = ja.decode(errors="replace") if isinstance(ja, bytes) else ja
                tb = jb.decode(errors="replace") if isinstance(jb, bytes) else jb
                d = list(difflib.unified_diff(ta.splitlines(), tb.splitlines(), "rails", "rust", n=0, lineterm=""))
                probs.append("body\n    " + "\n    ".join(x[:300] for x in d[:40]))
            else:
                probs.append(f"body\n  rails {str(ja)[:700]}\n  rust  {str(jb)[:700]}")
    tag = f"{c[0]} {c[1]} {c[2]} {str(c[3])[:80]}"
    if probs: print(f"DIFF {tag} -> {ra[0]}: " + "; ".join(probs))
    else: same += 1
for q in adb:
    print(f"db {'same' if adb[q] == bdb[q] else 'DIFF'}: {q[:90]}")
    if adb[q] != bdb[q]: print(f"  rails {adb[q]!r}\n  rust  {bdb[q]!r}")
print(f"{same} of {len(a)} identical")
