#!/usr/bin/env python3
"""Gate 1: GET /courses/:id/gradebook/submissions_upload/:assignment_id."""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    req = urllib.request.Request(base + path, headers=h)
    opener = urllib.request.build_opener(type("NR", (urllib.request.HTTPRedirectHandler,), {"redirect_request": lambda *a, **k: None}))
    try:
        r = opener.open(req)
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side', b, re.S) or re.search(r'<div class="TopLinks">.*?(?=</main>|<div id="right-side)', b, re.S)
    content = re.sub(r"\s+", " ", m.group(0)) if m else None
    title = re.findall(r"<title>(.*?)</title>", b, re.S)
    # the Rust layout's escaper writes `/` as `&#x2f;` in crumb hrefs (same URL)
    crumbs = [c.replace("&#x2f;", "/") for c in re.findall(r'<nav id="breadcrumbs".*?</nav>', b, re.S)]
    css = sorted(set(re.findall(r'show_submissions_upload', b)))
    return r.status, r.headers.get("Location"), content, title, [re.sub(r"\s+", " ", c) for c in crumbs], css


c = s["course_id"]
cases = [(f"/courses/{c}/gradebook/submissions_upload/{a}", "teacher") for a in s["asgs"]]
cases += [(f"/courses/{c}/gradebook/submissions_upload/{s['asgs'][3]}", "student"),
          (f"/courses/{c}/gradebook/submissions_upload/{s['asgs'][3]}", None),
          (f"/courses/{c}/gradebook/submissions_upload/999999", "teacher")]
same = 0
for p, who in cases:
    a, b = send(rails, p, who), send(rust, p, who)
    if a != b:
        print(f"DIFF {p} {who}")
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                print(f"  [{i}] rails {str(x)[:1500]}\n      rust  {str(y)[:1500]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
