#!/usr/bin/env python3
"""Gate 1 for courses#show for observers: one with no observee (Rails lists
the observer themself in OBSERVED_USERS_LIST) and one observing a student,
on a modules home and a feed home. Same DB for both servers; diffs status,
headers, page DOM and ENV. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for view in ("modules", "feed"):
    for who in ("lone", "parent"):
        total += 1
        ok += compare(f"{view} {who}", f"/courses/{s[view]['course']}", s[view][who], True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
