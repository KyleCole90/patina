#!/usr/bin/env python3
"""Gate 1 for courses#show with self-enrollment on: Join this Course (open
enrollment, viewer not active) and Drop this Course (self-enrolled), in a
course with open_enrollment and one without, for the teacher, an
account admin with no enrollment, a self-enrolled student and a plain student (an invited one is
auto-accepted by the first server it visits, so it can't be compared here). Same DB for
both servers; diffs status, headers, page DOM and ENV. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for course in ("open", "closed"):
    for who in ("teacher", "selfie", "plain", "admin"):
        total += 1
        ok += compare(f"{course} {who}", f"/courses/{s[course]}", s[who], True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
