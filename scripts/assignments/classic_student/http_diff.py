#!/usr/bin/env python3
"""Parity for assignments#show classic student + classic locked views.
Compares status, content-type, location, ENV, #content and #right-side HTML.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, re, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": now, "X-Canvas-Test-Time-Frozen": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    body = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', body)
    return r.status, r.headers.get("content-type"), r.headers.get("location"), body

def env_of(body):
    m = re.search(r'ENV = (\{.*?\});\n', body, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host"):
        env.pop(k, None)
    return env

def section(body, start, end):
    i = body.find(start)
    if i < 0:
        return None
    j = body.find(end, i)
    s = body[i:j if j > 0 else None]
    # Normalize whitespace between tags and base URLs (rails vs rust container IP)
    s = re.sub(r'http://www\.example\.com(?::\d+)?', 'http://www.example.com', s)
    return re.sub(r">\s+<", "><", re.sub(r"\s+", " ", s)).strip()

def parts(body):
    return {
        "content": section(body, '<div id="content" class="ic-Layout-contentMain"', '<div id="right-side-wrapper"'),
        "right": section(body, '<div id="sidebar_content">', '</aside>'),
    }

cases = []
cid = fx["course_id"]
for name, aid in fx["assignments"].items():
    cases.append((name, "student", f"/courses/{cid}/assignments/{aid}"))
cases.append(("future_lock", "observer", f"/courses/{cid}/assignments/{fx['assignments']['future_lock']}"))
cases.append(("plain", "observer", f"/courses/{cid}/assignments/{fx['assignments']['plain']}"))
cases.append(("plain", "outsider", f"/courses/{cid}/assignments/{fx['assignments']['plain']}"))
cases.append(("plain", None, f"/courses/{cid}/assignments/{fx['assignments']['plain']}"))
cases.append(("unpub_course", "student", f"/courses/{fx['unpub_course_id']}/assignments/{fx['unpub_assignment_id']}"))

n = ok = 0
for name, who, path in cases:
    n += 1
    x, y = send(rails, path, who), send(rust, path, who)
    ex, ey = env_of(x[3]), env_of(y[3])
    px, py = parts(x[3]), parts(y[3])
    if x[:3] == y[:3] and ex == ey and px == py:
        ok += 1
        continue
    print(f"DIFF {name} {who}: status {x[0]}/{y[0]} ct {x[1]}/{y[1]} loc {x[2]}/{y[2]}")
    if ex is not None and ey is not None:
        for k in sorted(set(ex) | set(ey)):
            if ex.get(k) != ey.get(k):
                print(f"  ENV[{k}] rails={str(ex.get(k))[:300]} rust={str(ey.get(k))[:300]}")
    for k in px:
        if px[k] != py[k]:
            a, b = str(px[k]), str(py[k])
            i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            print(f"  {k} @{i}: rails=...{a[max(0,i-80):i+200]}\n         rust=...{b[max(0,i-80):i+200]}")
print(f"{ok} of {n} identical (status, content-type, location, ENV, content, right side)")
sys.exit(0 if ok == n else 1)
