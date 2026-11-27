#!/usr/bin/env python3
"""Gate 1 for LTI 2 non-nav message handlers + grade_export/canvadocs plugin settings."""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def get(base, path, who):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": "text/html",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=30)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});\n", html)
    return json.loads(m.group(1)) if m else None


def extract_tabs(html):
    return re.findall(r'<a[^>]*class="[^"]*"[^>]*href="([^"]*)"[^>]*>([^<]*)</a>', html)


cid = s["course_id"]
cases = [
    ("gradebook_teacher", "teacher", f"/courses/{cid}/gradebook"),
    ("gradebook_student_refused", "student", f"/courses/{cid}/gradebook"),
    ("gradebook_outsider_refused", "outsider", f"/courses/{cid}/gradebook"),
    ("gradebook_anon_refused", None, f"/courses/{cid}/gradebook"),
    ("assignment_student_canvadocs", "student", f"/courses/{cid}/assignments/{s['asg_id']}"),
    ("wiki_page_teacher_canvadocs", "teacher", f"/courses/{cid}/pages/{s['page_url']}"),
]

same = 0
for name, who, path in cases:
    rs, rl, rb = get(rails, path, who)
    us, ul, ub = get(rust, path, who)
    probs = []
    if rs != us:
        probs.append(f"status {rs} vs {us}")
    if rl != ul:
        probs.append(f"location {rl!r} vs {ul!r}")
    if rs == 200 and us == 200:
        re_env, ue_env = extract_env(rb), extract_env(ub)
        if name == "gradebook_teacher":
            rg = (re_env or {}).get("GRADEBOOK_OPTIONS", {})
            ug = (ue_env or {}).get("GRADEBOOK_OPTIONS", {})
            for k in ("post_grades_feature", "publish_to_sis_enabled", "post_grades_ltis"):
                if rg.get(k) != ug.get(k):
                    probs.append(f"GRADEBOOK_OPTIONS[{k}]: rails={rg.get(k)!r} rust={ug.get(k)!r}")
        if (re_env is None) != (ue_env is None):
            probs.append(f"ENV presence mismatch")
    if probs:
        print(f"DIFF {name} ({who} {path})\n  " + "\n  ".join(probs))
    else:
        print(f"PASS {name} ({who} {path}) status={rs}")
        same += 1

print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
