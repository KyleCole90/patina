#!/usr/bin/env python3
"""Gate 1 for the pages the "V2 reload 500ms debounce" fallbacks proxied.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON
Reuses modules-html's page comparison (status, headers, ENV, title,
body class, #content and #breadcrumbs DOM)."""
import os
import sys

rails, rust, setup = sys.argv[1:4]
src = open(os.path.join(os.path.dirname(__file__), "../modules-html/http_diff.py")).read()
# definitions only: stop before modules-html's own cases
ns = {"__name__": "modules_html_diff"}
sys.argv = [sys.argv[0], rails, rust, setup, "none"]
exec(src[: src.index("\nc_v2 = s[")], ns)
s = ns["s"]
c, a1, a2 = s["course"], s["asg"], s["asg2"]
cases = [
    ("modules index, student with progressions", f"/courses/{c}/modules", "student", 200),
    ("course home (modules), student with progressions", f"/courses/{c}", "student", 200),
    ("assignment in expanded module, student", f"/courses/{c}/assignments/{a1}", "student", 200),
    ("assignment in collapsed module, student", f"/courses/{c}/assignments/{a2}", "student", 200),
    ("modules index, teacher", f"/courses/{c}/modules", "teacher", 200),
    ("modules index, outsider refused", f"/courses/{c}/modules", "outsider", 401),
    ("assignment, outsider refused", f"/courses/{c}/assignments/{a1}", "outsider", 401),
]
fails = 0
for label, path, who, expect in cases:
    for run in range(3):
        probs = ns["check_html_page"](label, path, who, expect)
        if probs:
            fails += 1
            print(f"DIFF [{label}] run {run + 1} {path}:")
            for p in probs:
                print("  " + p)
    print(f"{'ok  ' if not probs else 'FAIL'} {label}")
print(f"{len(cases) * 3 - fails} of {len(cases) * 3} identical")
sys.exit(1 if fails else 0)
