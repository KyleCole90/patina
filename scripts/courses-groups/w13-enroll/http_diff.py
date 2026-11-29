#!/usr/bin/env python3
"""Gate 1 for GET /enroll/:code (self_enrollments#new): open and closed
registration, logged out and in, already enrolled (with ?enrolled=1),
future, unpublished, full, blueprint and concluded courses, an unknown
code. Same DB for both servers; diffs status, headers and the whole page.
Usage: http_diff.py SLOT"""
import sys

import os
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

ok = total = 0
for mode in ("open", "terms", "closed"):
    s = setup(f"{HERE}/setup.rb", mode)
    c = s["codes"]
    cases = [
        ("anon pub", f"/enroll/{c['pub']}", None, True),
        ("anon future", f"/enroll/{c['future']}", None, True),
        ("anon unpub", f"/enroll/{c['unpub']}", None, True),
        ("anon full", f"/enroll/{c['full']}", None, True),
        ("anon blueprint", f"/enroll/{c['blueprint']}", None, True),
        ("anon concluded", f"/enroll/{c['closed']}", None, False),
        ("outsider pub", f"/enroll/{c['pub']}", s["outsider"], True),
        ("outsider full", f"/enroll/{c['full']}", s["outsider"], True),
        ("member pub", f"/enroll/{c['pub']}", s["member"], True),
        ("member pub enrolled", f"/enroll/{c['pub']}?enrolled=1", s["member"], True),
        ("member future", f"/enroll/{c['future']}", s["member"], True),
        ("member future enrolled", f"/enroll/{c['future']}?enrolled=1", s["member"], True),
        ("member unpub enrolled", f"/enroll/{c['unpub']}?enrolled=1", s["member"], True),
        ("member blueprint", f"/enroll/{c['blueprint']}", s["member"], True),
        ("unknown", "/enroll/NOSUCH", None, False),
    ]
    for name, path, who, expect_rust in cases:
        total += 1
        ok += compare(f"{mode} {name}", path, who, expect_rust)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
