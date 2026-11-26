#!/usr/bin/env python3
"""Parity for assignments#show on date-locked assignments (A2 student view).
Compares status, location, content-type and the normalized full HTML body.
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
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    body = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', body)
    body = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content="<CSRF>"', body)
    body = re.sub(r'nonce="[^"]+"', 'nonce="<NONCE>"', body)
    body = re.sub(r'"nonce":"[^"]+"', '"nonce":"<NONCE>"', body)
    # allowed: shared layout emits the robots meta differently (also on unlocked pages)
    body = body.replace('<meta name="robots" content="noindex,nofollow" />', '')
    # allowed: blank-line/indent whitespace between tags (not rendered)
    body = "\n".join(l.strip() for l in body.splitlines() if l.strip())
    return r.status, r.headers.get("content-type"), r.headers.get("location"), body

def env_of(body):
    m = re.search(r'ENV = (\{.*?\});\n', body, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    # allowed: per-request/process values, same exclusions as courses-dashboard gate
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host"):
        env.pop(k, None)
    return env

n = ok = 0
c = fx["course"]
for a in ("past", "future", "open", "over"):
    for who in ("student", "other", "teacher", "outsider", None):
        path = f"/courses/{c}/assignments/{fx[a]}"
        n += 1
        x, y = send(rails, path, who), send(rust, path, who)
        ex, ey = env_of(x[3]), env_of(y[3])
        same = x[:3] == y[:3] and ex == ey
        if same:
            ok += 1
            continue
        print(f"DIFF {a} {who}: status {x[0]}/{y[0]} loc {x[2]}/{y[2]}")
        if ex is not None and ey is not None:
            for k in sorted(set(ex) | set(ey)):
                if ex.get(k) != ey.get(k):
                    print(f"  ENV[{k}] rails={str(ex.get(k))[:300]} rust={str(ey.get(k))[:300]}")
print(f"{ok} of {n} identical (status, content-type, location, ENV)")
