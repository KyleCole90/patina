#!/usr/bin/env python3
"""Gate 1: submissions#show on a checkpoints parent, Rails vs Rust.
Usage: RAILS RUST SETUP_JSON"""
import json, re, sys, urllib.request, urllib.error
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None

OP = urllib.request.build_opener(NoRedir())

def _unused_reset(user_id):
    subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc",
         f"DELETE FROM content_participations WHERE user_id = {user_id};"],
        check=True, capture_output=True
    )

def fetch(base, path, pseudonym):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Pseudonym": str(S[pseudonym]),
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-11-26T20:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    try:
        r = OP.open(urllib.request.Request(base + path, headers=h))
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")

def extract_env(html):
    m = re.search(r"^\s*ENV\s*=\s*(\{.*\});\s*$", html, re.MULTILINE)
    return json.loads(m.group(1)) if m else None

def extract_content(html):
    m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', html, re.DOTALL)
    return m.group(1) if m else ""

def extract_crumbs(html):
    m = re.search(r'<nav id="breadcrumbs"[^>]*>(.*?)</nav>', html, re.DOTALL)
    if not m:
        return ""
    s = re.sub(r"\s+", " ", m.group(1)).strip()
    return s.replace("&#x2f;", "/")

def norm_html(s):
    s = re.sub(r'preview=1&amp;rand=\d+', 'preview=1&amp;rand=<RAND>', s)
    return re.sub(r"\s+", " ", s).strip()

def first_diff(a, b, path="$"):
    if type(a) != type(b):
        return f"{path}: type {type(a).__name__}({a!r}) != {type(b).__name__}({b!r})"
    if isinstance(a, dict):
        ka, kb = set(a.keys()), set(b.keys())
        if ka != kb:
            return f"{path}: keys only_rails={sorted(ka - kb)} only_rust={sorted(kb - ka)}"
        for k in sorted(ka):
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return ""
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: len rails={len(a)} != rust={len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return ""
    if a != b:
        return f"{path}: rails={a!r} != rust={b!r}"
    return ""


c, a = S["course"], S["a"]
cases = [("teacher", f"/courses/{c}/assignments/{a}/submissions/{S['s1']}"),
         ("teacher", f"/courses/{c}/assignments/{a}/submissions/{S['s2']}"),
         ("t1", f"/courses/{c}/assignments/{a}/submissions/{S['s1']}"),
         ("t2", f"/courses/{c}/assignments/{a}/submissions/{S['s2']}"),
         ("t2", f"/courses/{c}/assignments/{a}/submissions/{S['s1']}")]
same = 0
for tok, path in cases:
    ra, ua = fetch(RAILS, path, tok), fetch(RUST, path, tok)
    d = "" if ra[0] == ua[0] else f"status {ra[0]} != {ua[0]}"
    if not d and ra[0] == 200:
        d = first_diff(extract_env(ra[2]), extract_env(ua[2]), "$ENV")
        if not d:
            cr, cu = norm_html(extract_content(ra[2])), norm_html(extract_content(ua[2]))
            if cr != cu:
                i = next((k for k, (x, y) in enumerate(zip(cr, cu)) if x != y), min(len(cr), len(cu)))
                d = f"content @{i}: rails={cr[i-80:i+120]!r} rust={cu[i-80:i+120]!r}"
    if d:
        print("DIFF", tok, path, d[:1500])
    else:
        same += 1
        print("same", ra[0], tok, path)
# mark_read side effects: the owner's view marks the parent and both checkpoint
# submissions read; run each server alone from the same unread state.
import subprocess
def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d",
                           S.get("db", "canvas_test_6"), "-Atc", q], check=True, capture_output=True, text=True).stdout
uid = S["s1"]
q_rows = (f"SELECT cp.content_type, s.assignment_id = {a} AS parent, cp.workflow_state, cp.content_item "
          f"FROM content_participations cp JOIN submissions s ON s.id = cp.content_id "
          f"WHERE cp.user_id = {uid} ORDER BY parent, s.assignment_id")
reset = (f"DELETE FROM content_participations WHERE user_id = {uid}; "
         f"UPDATE content_participation_counts SET unread_count = 0 WHERE user_id = {uid}")
out = {}
for name, base in [("rails", RAILS), ("rust", RUST)]:
    psql(reset)
    fetch(base, f"/courses/{c}/assignments/{a}/submissions/{uid}", "t1")
    out[name] = psql(q_rows)
cases.append(("t1", "mark_read side effects"))
if out["rails"] == out["rust"] and out["rails"].strip():
    same += 1
    print("same", "mark_read rows:", out["rails"].strip().replace("\n", "; "))
else:
    print("DIFF mark_read rows", repr(out["rails"]), "|", repr(out["rust"]))
print(f"{same} of {len(cases)} identical")
