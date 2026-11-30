#!/usr/bin/env python3
"""Gate 1 for /courses with enrollment-state buckets: a student with a
future course, a restricted future course (listed without a link), one in
an account that restricts future listing (left out), a current one and a
concluded one; a teacher with a future unpublished course; an invitee
(their invitation row stays on Rails). Same DB for both servers; diffs
status, headers, page DOM and ENV. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for who, served in [("student", True), ("teacher", True), ("invitee", False)]:
    total += 1
    ok += compare(who, "/courses", s[who], served)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
