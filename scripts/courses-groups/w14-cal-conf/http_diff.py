#!/usr/bin/env python3
"""Gate 1 for calendars#show with the BigBlueButton plugin enabled
(`ENV.conferences.conference_types` with the contexts that grant
:create_conferences), with recording off and on, for a teacher, a student
in a group and an account admin. Same DB for both servers; diffs status,
headers, page DOM and ENV. Removes the plugin setting at the end.
Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

ok = total = 0
try:
    for rec in ("plain", "recording"):
        s = setup(f"{HERE}/setup.rb", rec)
        for who in ("teacher", "student", "admin"):
            total += 1
            ok += compare(f"{rec} {who}", "/calendar", s[who], True)
finally:
    setup(f"{HERE}/setup.rb", "off")
print(f"{ok}/{total} identical")
sys.exit(ok != total)
