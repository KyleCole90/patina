#!/usr/bin/env python3
"""Gate 1 HTTP parity for submissions/previews#show (originality_score, historical version, flash notice)."""
import json, re, sys, urllib.request, urllib.error

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def fetch(pid, base, path):
    req = urllib.request.Request(
        base + path,
        headers={
            "Host": "www.example.com",
            "Accept": "text/html",
            "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Pseudonym": str(pid),
            "X-Canvas-Test-Now": "2026-11-27T12:00:00Z",
            "X-Canvas-Test-Time-Frozen": "1",
        },
    )
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def extract_content(html):
    m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*</div>', html, re.S)
    body = m.group(1) if m else html
    body = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', body)
    body = re.sub(r'\s+', ' ', body).strip()
    return body

def extract_notices(html):
    m = re.search(r'"notices":(\[.*?\])(?:,"|})', html)
    return json.loads(m.group(1)) if m else None

c = S["course"]
s1 = S["s1"]["id"]
tp = S["teacher"]["p"]
sp = S["s1"]["p"]

cases = [
    ("originality_score teacher", tp, f"/courses/{c}/assignments/{S['asg_orig']}/submissions/{s1}?preview=1"),
    ("originality_score student", sp, f"/courses/{c}/assignments/{S['asg_orig']}/submissions/{s1}?preview=1"),
    ("originality_score other student refused", S["s2"]["p"], f"/courses/{c}/assignments/{S['asg_orig']}/submissions/{s1}?preview=1"),
    ("historical version 0", tp, f"/courses/{c}/assignments/{S['asg_hist']}/submissions/{s1}?preview=1&version=0"),
    ("historical version 1", tp, f"/courses/{c}/assignments/{S['asg_hist']}/submissions/{s1}?preview=1&version=1"),
    ("flash notice not visible to student", sp, f"/courses/{c}/assignments/{S['asg_flash']}/submissions/{s1}?preview=1"),
]

passed = 0
for name, pid, path in cases:
    sr, br = fetch(pid, RAILS, path)
    su, bu = fetch(pid, RUST, path)
    if sr != su:
        print(f"  FAIL  {name}: status rails={sr} != rust={su}")
        continue
    cr, cu = extract_content(br), extract_content(bu)
    nr, nu = extract_notices(br), extract_notices(bu)
    if cr == cu and nr == nu:
        passed += 1
        print(f"  PASS  {name} (notices={nr})")
    else:
        print(f"  FAIL  {name}:")
        if nr != nu:
            print(f"    notices rails={nr} != rust={nu}")
        if cr != cu:
            for i in range(min(len(cr), len(cu))):
                if cr[i] != cu[i]:
                    print(f"    content diff@{i}:\n      R: {cr[max(0,i-40):i+120]}\n      U: {cu[max(0,i-40):i+120]}")
                    break
            else:
                print(f"    content len rails={len(cr)} rust={len(cu)}")

print(f"{passed} of {len(cases)} identical")
sys.exit(0 if passed == len(cases) else 1)
