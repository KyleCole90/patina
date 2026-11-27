#!/usr/bin/env python3
"""Parity for assignments#show with active rubric + assignments#rubric partial.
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
        return r.status, r.headers.get("Content-Type"), r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Content-Type"), e.headers.get("Location"), e.read().decode("utf-8", "replace")

def norm_html(s):
    s = re.sub(r'\s+', ' ', s).strip()
    s = re.sub(r'value="[A-Za-z0-9+/=_-]{40,}"', 'value="<CSRF>"', s)
    s = re.sub(r'> <', '><', s)
    return s

def extract_env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    if not m:
        return None
    d = json.loads(m.group(1))
    for k in ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles"):
        d.pop(k, None)
    return d

def extract_section(html, div_id):
    m = re.search(rf'<div id="{div_id}"[^>]*>(.*?)</div>\s*</div>\s*(?:<div id="right-side|<footer|</div>)', html, re.S)
    return norm_html(m.group(1)) if m else norm_html(html)

cid, aid = fx["course_id"], fx["asg_id"]
ceid, aeid = fx["course_enh_id"], fx["asg_enh_id"]
cases = [
    ("show_teacher_rubric", "teacher", f"/courses/{cid}/assignments/{aid}", False),
    ("show_student_rubric", "student", f"/courses/{cid}/assignments/{aid}", False),
    ("show_teacher_enh_rubric", "teacher", f"/courses/{ceid}/assignments/{aeid}", False),
    ("show_outsider_refused", "outsider", f"/courses/{cid}/assignments/{aid}", False),
    ("rubric_partial_teacher", "teacher", f"/courses/{cid}/assignments/{aid}/rubric", True),
    ("rubric_partial_student", "student", f"/courses/{cid}/assignments/{aid}/rubric", True),
    ("rubric_partial_outsider", "outsider", f"/courses/{cid}/assignments/{aid}/rubric", True),
]

ok = 0
for name, who, path, is_partial in cases:
    sx, cx, lx, bx = fetch(rails, path, who)
    sy, cy, ly, by = fetch(rust, path, who)
    diffs = []
    if sx != sy:
        diffs.append(f"status {sx}/{sy}")
    if lx != ly:
        diffs.append(f"loc {lx}/{ly}")
    if sx == 200 and sy == 200:
        if is_partial:
            nx, ny = norm_html(bx), norm_html(by)
            if nx != ny:
                i = next((k for k, (a, b) in enumerate(zip(nx, ny)) if a != b), min(len(nx), len(ny)))
                diffs.append(f"partial @{i}:\n  rails=...{nx[max(0,i-60):i+140]}\n  rust =...{ny[max(0,i-60):i+140]}")
        else:
            ex, ey = extract_env(bx), extract_env(by)
            if ex != ey and ex is not None and ey is not None:
                for k in sorted(set(ex) | set(ey)):
                    if ex.get(k) != ey.get(k):
                        diffs.append(f"ENV[{k}] rails={str(ex.get(k))[:200]} rust={str(ey.get(k))[:200]}")
            mx = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', bx, re.S)
            my = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', by, re.S)
            if mx and my:
                nx, ny = norm_html(mx.group(1)), norm_html(my.group(1))
                if nx != ny:
                    i = next((k for k, (a, b) in enumerate(zip(nx, ny)) if a != b), min(len(nx), len(ny)))
                    diffs.append(f"content @{i}:\n  rails=...{nx[max(0,i-60):i+140]}\n  rust =...{ny[max(0,i-60):i+140]}")
    if not diffs:
        ok += 1
    else:
        print(f"DIFF {name}:")
        for d in diffs[:6]:
            print(f"  {d}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
