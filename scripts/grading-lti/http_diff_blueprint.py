#!/usr/bin/env python3
"""Gate 1 for course_paces#index in blueprint master and child courses:
GETs /courses/:id/course_pacing as admin, teacher and student (refused)
from Rails and Rust on the same DB state; diffs status, headers, title and
ENV key by key. Usage: http_diff_blueprint.py RAILS RUST SETUP_JSON"""
import json, re, sys, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
NOW = "2026-05-04T12:00:00.000000Z"

def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "Accept": "text/html"}
    if who == "api":
        h["Accept"], h["Authorization"] = "application/json", "Bearer " + s["admin_tok"]
    else:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

def env(t):
    m = re.search(r"ENV = (\{.*?\});\n", t, re.S)
    return json.loads(m.group(1)) if m else None

def title(t):
    m = re.search(r"<title>(.*?)</title>", t)
    return m.group(1) if m else None

same = total = 0
for who in ["admin", "teacher", "student"]:
    for c in s["courses"]:
        path = f"/courses/{c}/course_pacing"
        a, b = send(rails, path, who), send(rust, path, who)
        total += 1
        probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
        probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in ["content-type", "cache-control", "location"]
                  if a[1].get(h) != b[1].get(h)]
        if title(a[2]) != title(b[2]):
            probs.append(f"title {title(a[2])!r} vs {title(b[2])!r}")
        ea, eb = env(a[2]), env(b[2])
        if (ea is None) != (eb is None):
            probs.append(f"ENV present rails={ea is not None} rust={eb is not None}")
        elif ea:
            for k in sorted(set(ea) | set(eb)):
                if ea.get(k) != eb.get(k):
                    probs.append(f"ENV.{k}\n    rails {json.dumps(ea.get(k))[:300]}\n    rust  {json.dumps(eb.get(k))[:300]}")
        if who == "admin" and ea:
            print(f"  {c} MASTER_COURSE_DATA={json.dumps(ea.get('MASTER_COURSE_DATA'))}")
        if probs:
            print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
        else:
            same += 1
for c in s["courses"]:
    for path in [f"/api/v1/courses/{c}", f"/api/v1/courses/{c}?include[]=term"]:
        a, b = send(rails, path, "api"), send(rust, path, "api")
        total += 1
        ja, jb = json.loads(a[2] or "null"), json.loads(b[2] or "null")
        if a[0] != b[0] or ja != jb or a[1].get("content-type") != b[1].get("content-type"):
            print(f"DIFF api {path} {a[0]} vs {b[0]}\n    rails {a[2][:500]}\n    rust  {b[2][:500]}")
        else:
            same += 1
            if path.endswith(str(c)):
                print(f"  api {c} " + json.dumps({k: ja.get(k) for k in ja if k.startswith("blueprint")}))
print(f"{same} of {total} identical")
