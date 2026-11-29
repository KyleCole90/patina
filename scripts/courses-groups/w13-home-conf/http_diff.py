#!/usr/bin/env python3
"""Gate 1 for courses#show (feed home) with web conferences: a live one
with a duration, a long-running one, an ended one and one never started,
for the initiator (End it now), an invitee, a classmate not invited, and
a course whose only conference never started. Same DB for both servers;
diffs status, headers, the page DOM and ENV. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for name, course, who in [("teacher", "course", "teacher"), ("student", "course", "student"), ("other", "course", "other"),
                          ("idle course", "course2", "student")]:
    total += 1
    ok += compare(name, f"/courses/{s[course]}", s[who], True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
