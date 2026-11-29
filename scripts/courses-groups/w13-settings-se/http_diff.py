#!/usr/bin/env python3
"""Gate 1 for courses#settings with self-enrollment on: the open
enrollment message and checkbox, for a course with a code, one without,
a blueprint and an SIS course (manually_created hides it), under the
`manually_created` and `any` account settings. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

ok = total = 0
for mode in ("manually_created", "any"):
    s = setup(f"{HERE}/setup.rb", mode)
    for k in ("on", "off", "bp", "sis"):
        total += 1
        ok += compare(f"{mode} {k}", f"/courses/{s[k]}/settings", s["teacher"], True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
