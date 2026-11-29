#!/usr/bin/env python3
"""Gate 1 (HTTP parity), wave 13 files-media: JSON/redirect cases from a setup JSON "reqs" list.
Each req: [name, method, path, who] (+ optional host). Compares status, content-type, location
(sf_verifier claims decoded, minus jti/exp), and the parsed JSON body."""
import base64, json, re, sys, urllib.error, urllib.request, urllib.parse

rails, rust, setup_path = sys.argv[1:4]
s = json.load(open(setup_path))
NOW = "2026-11-25T12:00:00Z"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

opener = urllib.request.build_opener(NoRedirect())

def fetch(base, m, path, who, host):
    html = "/files/" in path and "/api/" not in path
    h = {"Host": host or "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml" if html else "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if who == "token":
        h["Authorization"] = "Bearer " + s["token"]
    elif who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    req = urllib.request.Request(base + path, headers=h, method=m, data=b"" if m != "GET" else None)
    try:
        r = opener.open(req, timeout=30)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()

def claims(tok):
    p = tok.split(".")[1]
    d = json.loads(base64.urlsafe_b64decode(p + "=" * (-len(p) % 4)))
    d.pop("jti", None); d.pop("exp", None)
    return d

def norm_loc(loc):
    if not loc:
        return loc
    u = urllib.parse.urlsplit(loc)
    q = urllib.parse.parse_qsl(u.query, keep_blank_values=True)
    out = []
    for k, v in q:
        out.append((k, claims(v) if k == "sf_verifier" else v))
    return (u.scheme, u.netloc, u.path, out)

def body(h, b):
    if "json" in h.get("content-type", ""):
        try:
            return json.loads(b)
        except Exception:
            return b.decode("utf-8", "replace")
    return b.decode("utf-8", "replace")

same = 0
for r in s["reqs"]:
    name, m, path, who = r[:4]
    host = r[4] if len(r) > 4 else None
    if m == "FOLLOW":
        # take Rails' redirect (a real sf_verifier) and send it to both on the file host
        loc = fetch(rails, "GET", path, who, host)[1].get("location", "")
        u = urllib.parse.urlsplit(loc)
        m, path, host = "GET", u.path + ("?" + u.query if u.query else ""), u.netloc
    a = fetch(rails, m, path, who, host)
    b = fetch(rust, m, path, who, host)
    diffs = []
    if a[0] != b[0]:
        diffs.append(f"status rails={a[0]} rust={b[0]}")
    for k in ["content-type", "cache-control", "content-disposition", "x-robots-tag", "expires", "pragma"]:
        if a[1].get(k) != b[1].get(k):
            diffs.append(f"{k}: rails={a[1].get(k)} rust={b[1].get(k)}")
    la, lb = norm_loc(a[1].get("location")), norm_loc(b[1].get("location"))
    if la != lb:
        diffs.append(f"location:\n  rails={la}\n  rust ={lb}")
    ba, bb = body(a[1], a[2]), body(b[1], b[2])
    if a[0] in (301, 302):
        ba = bb = None  # the redirect body echoes the location
    if isinstance(ba, dict) and "error_report_id" in ba:
        ba.pop("error_report_id"); bb.pop("error_report_id", None) if isinstance(bb, dict) else None
    if ba != bb:
        if isinstance(ba, dict) and isinstance(bb, dict):
            for k in sorted(set(ba) | set(bb)):
                if ba.get(k) != bb.get(k):
                    diffs.append(f"body.{k}: rails={json.dumps(ba.get(k))[:300]} rust={json.dumps(bb.get(k))[:300]}")
        else:
            diffs.append(f"body: rails={str(ba)[:300]!r} rust={str(bb)[:300]!r}")
    if diffs:
        print(f"DIFF {name} ({m} {path})"); [print("  " + d) for d in diffs]
    else:
        same += 1
        print(f"same {name} {a[0]}")
print(f"{same}/{len(s['reqs'])} identical")
sys.exit(0 if same == len(s["reqs"]) else 1)
