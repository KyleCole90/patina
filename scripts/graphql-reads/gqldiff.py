"""Shared Gate 1 helper: send one GraphQL request to Rails and to Rust on the
same DB state and compare status and JSON body."""
import json
import urllib.error
import urllib.request


def post(base, pid, op, doc, variables):
    body = json.dumps({"operationName": op, "query": doc, "variables": variables}).encode()
    req = urllib.request.Request(
        f"{base}/api/graphql", data=body, method="POST",
        headers={"Host": "www.example.com", "Content-Type": "application/json",
                 "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
                 "X-Canvas-Test-Pseudonym": str(pid)})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode() or "null")


def paths(a, b, p="$", out=None):
    out = [] if out is None else out
    if type(a) != type(b):
        out.append(f"{p}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}")
    elif isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                out.append(f"{p}.{k}: {'missing in rails' if k not in a else 'missing in rust'}")
            else:
                paths(a[k], b[k], f"{p}.{k}", out)
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{p}: len {len(a)} != {len(b)}")
        for i, (x, y) in enumerate(zip(a, b)):
            paths(x, y, f"{p}[{i}]", out)
    elif a != b:
        out.append(f"{p}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}")
    return out


def run(rails, rust, op, doc, cases):
    ok = bad = 0
    for label, pid, v in cases:
        rs, rb = post(rails, pid, op, doc, v)
        us, ub = post(rust, pid, op, doc, v)
        if rs != us or rb != ub:
            bad += 1
            print(f"DIFF {label}: status rails={rs} rust={us}")
            for line in paths(rb, ub)[:30]:
                print("  ", line)
        else:
            ok += 1
            print(f"OK   {label} ({rs}) {json.dumps(rb)[:160]}")
    print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
    return bad
