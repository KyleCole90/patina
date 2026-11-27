#!/usr/bin/env python3
"""Parity for assignments#edit module overrides + query prefill params + show module overrides.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, re, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def fetch(base, path, who):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **kw): return None
    opener = urllib.request.build_opener(NoRedirect)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")

def extract_env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    if not m:
        return None
    d = json.loads(m.group(1))
    for k in ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles"):
        d.pop(k, None)
    if isinstance(d.get("ASSIGNMENT"), dict):
        d["ASSIGNMENT"].pop("secure_params", None)
    return d

cid, aid, ag2 = fx["course_id"], fx["asg_id"], fx["ag2_id"]
cases = [
    ("edit_module_overrides", "teacher", f"/courses/{cid}/assignments/{aid}/edit"),
    ("new_query_prefill", "teacher", f"/courses/{cid}/assignments/new?title=Prefilled+Title&points_possible=25&due_at=2026-12-01T23:59:59Z&submission_types=online_upload&assignment_group_id={ag2}&post_to_sis=true"),
    ("new_query_name_param", "teacher", f"/courses/{cid}/assignments/new?name=pink+panther&points_possible=3&due_at=2015-07-31T23:59:59Z"),
    ("edit_query_prefill", "teacher", f"/courses/{cid}/assignments/{aid}/edit?title=Override+Title&points_possible=50"),
    ("new_discussion_redirect", "teacher", f"/courses/{cid}/assignments/new?submission_types=discussion_topic&title=Disc+Prefill"),
    ("edit_student_refused", "student", f"/courses/{cid}/assignments/{aid}/edit"),
    ("new_outsider_refused", "outsider", f"/courses/{cid}/assignments/new?title=Nope"),
]

ok = 0
for name, who, path in cases:
    sx, lx, bx = fetch(rails, path, who)
    sy, ly, by = fetch(rust, path, who)
    diffs = []
    if sx != sy:
        diffs.append(f"status {sx}/{sy}")
    if lx != ly:
        diffs.append(f"loc {lx}/{ly}")
    if sx == 200 and sy == 200:
        ex, ey = extract_env(bx), extract_env(by)
        if ex != ey:
            for k in sorted(set(ex or {}) | set(ey or {})):
                if (ex or {}).get(k) != (ey or {}).get(k):
                    diffs.append(f"ENV[{k}] rails={str((ex or {}).get(k))[:260]} rust={str((ey or {}).get(k))[:260]}")
    if not diffs:
        ok += 1
    else:
        print(f"DIFF {name}:")
        for d in diffs[:6]:
            print(f"  {d}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
