#!/usr/bin/env python3
"""Gate 1 for blueprint-fallbacks: reseeds, sends the same requests to Rails
and to Rust, diffs status, headers, body, and DB rows/versions, and verifies
served="rust" from the Rust server log via rust/scripts/served.py.
Usage: http_diff.py RAILS_URL RUST_URL SEED_CMD DB GROUP"""
import datetime
import difflib
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from importlib import import_module

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPTS_DIR = os.path.dirname(HERE)
sys.path.insert(0, SCRIPTS_DIR)
from served import served_by

rails, rust, seed_cmd, db, group = sys.argv[1:6]
HEADERS = ["content-type", "location", "cache-control", "pragma", "www-authenticate", "x-total-items"]
cases_mod = import_module(f"cases_{group}")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def seed():
    out = subprocess.check_output(seed_cmd, shell=True, text=True).strip()
    return json.loads(out.splitlines()[-1])


def req(base, s, c):
    who, method, path, body = c[:4]
    extra = c[4] if len(c) > 4 else {}
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "X-Canvas-Test-Forgery": "0",
    }
    if who and who.endswith("_session"):
        h["X-Canvas-Test-Pseudonym"] = str(s[who[:-8] + "_pseudonym"])
    elif who:
        h["Authorization"] = "Bearer " + s[who + "_token"]
    data = None
    if isinstance(body, (dict, list)) and extra.get("Content-Type") == "application/json":
        data = json.dumps(body).encode()
    elif isinstance(body, dict):
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    elif isinstance(body, list):
        data = urllib.parse.urlencode(body).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    elif isinstance(body, str):
        data = body.encode()
    h.update(extra)
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


TODAY = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
SEED_RANDOM_KEYS = {"lti_context_id", "secure_params", "uuid"}


def mask_seed_times(v):
    if isinstance(v, str):
        return re.sub(TODAY + r"T[0-9:.]+Z", "<seed time>", v)
    if isinstance(v, list):
        return [mask_seed_times(x) for x in v]
    if isinstance(v, dict):
        return {k: "<seed>" if k in SEED_RANDOM_KEYS else mask_seed_times(x) for k, x in v.items()}
    return v


def default_mask(t):
    t = re.sub(r'nonce="[^"]*"', 'nonce=""', t)
    t = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value=""', t)
    t = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content=""', t)
    t = re.sub(
        r'"(current_user_uuid|current_user_usage_metrics_id|DOMAIN_ROOT_ACCOUNT_UUID|user_cache_key)":"[^"]*"',
        r'"\1":"<seed>"',
        t,
    )
    if "<html" in t[:500]:
        t = t.replace("&#x2f;", "/")
        t = re.sub(r"\s+", " ", t)
        t = re.sub(r">\s*<", ">\n<", t).strip()
        t = re.sub(r"(ENV = \{.*?\});", lambda m: m.group(1).replace(',"', ',\n"'), t)
    return t


def dump():
    out = {}
    for q in cases_mod.DB_QUERIES:
        val = subprocess.check_output(
            ["docker", "compose", "exec", "-T", "postgres", "psql", "-U", "postgres", "-d", db, "-tA", "-c", q],
            text=True,
        ).strip()
        val = re.sub(TODAY + r"[ T][0-9:.]+", "<seed time>", val)
        out[q] = val
    return out


def run(base):
    s = seed()
    res = [(c, req(base, s, c)) for c in cases_mod.cases(s)]
    return res, dump()


a, adb = run(rails)
b, bdb = run(rust)
same = 0
rust_count = 0
proxy_cases = []

for (c, ra), (_, rb) in zip(a, b):
    who_served = served_by(rb[1])
    if who_served == "rust":
        rust_count += 1
    else:
        proxy_cases.append((f"{c[0]} {c[1]} {c[2]}", who_served))

    probs = [f"status {ra[0]} vs {rb[0]}"] if ra[0] != rb[0] else []
    probs += [
        f"{h}: {ra[1].get(h)!r} vs {rb[1].get(h)!r}"
        for h in HEADERS
        if ra[1].get(h) != rb[1].get(h)
    ]
    if ra[2] != rb[2]:
        try:
            ja, jb = json.loads(ra[2]), json.loads(rb[2])
        except ValueError:
            ja, jb = ra[2], rb[2]
        if isinstance(ja, bytes):
            ja = default_mask(ja.decode(errors="replace"))
        if isinstance(jb, bytes):
            jb = default_mask(jb.decode(errors="replace"))
        ja, jb = mask_seed_times(ja), mask_seed_times(jb)
        if hasattr(cases_mod, "mask"):
            ja, jb = cases_mod.mask(ja), cases_mod.mask(jb)
        if repr(ja) != repr(jb) and not isinstance(ja, str) and ja == jb:
            probs.append("JSON key order only")
        elif repr(ja) != repr(jb):
            if isinstance(ja, (str, bytes)) and isinstance(jb, (str, bytes)):
                ta = ja.decode(errors="replace") if isinstance(ja, bytes) else ja
                tb = jb.decode(errors="replace") if isinstance(jb, bytes) else jb
                d = list(difflib.unified_diff(ta.splitlines(), tb.splitlines(), "rails", "rust", n=0, lineterm=""))
                probs.append("body\n    " + "\n    ".join(x[:300] for x in d[:40]))
            else:
                out = []

                def walk(x, y, p=""):
                    if isinstance(x, dict) and isinstance(y, dict):
                        for k in list(dict.fromkeys(list(x) + list(y))):
                            if k not in x or k not in y:
                                out.append(f"{p}/{k} only in {'rails' if k in x else 'rust'}")
                            else:
                                walk(x[k], y[k], f"{p}/{k}")
                    elif isinstance(x, list) and isinstance(y, list) and len(x) == len(y):
                        for i, (u, v) in enumerate(zip(x, y)):
                            walk(u, v, f"{p}[{i}]")
                    elif x != y:
                        out.append(f"{p}: {str(x)[:150]!s} | {str(y)[:150]!s}")

                walk(ja, jb)
                probs.append("body\n    " + "\n    ".join(out[:20]) if out else "JSON key order only")
    tag = f"{c[0]} {c[1]} {c[2]} {str(c[3])[:80]}"
    if probs:
        print(f"DIFF [{who_served}] {tag} -> {ra[0]}: " + "; ".join(probs))
    else:
        same += 1

db_diffs = 0
for q in adb:
    ok = adb[q] == bdb[q]
    if not ok:
        db_diffs += 1
    print(f"db {'same' if ok else 'DIFF'}: {q[:95]}")
    if not ok:
        for x in list(difflib.unified_diff(adb[q].split("\n"), bdb[q].split("\n"), "rails", "rust", n=0, lineterm=""))[:30]:
            print("    " + x[:400])

print(f"{same} of {len(a)} identical; served_by_rust: {rust_count} of {len(a)}; db_diffs: {db_diffs}")
if proxy_cases:
    for tag, w in proxy_cases:
        print(f"  NOT_RUST ({w}): {tag}")
if same != len(a) or db_diffs != 0 or rust_count != len(a):
    sys.exit(1)
