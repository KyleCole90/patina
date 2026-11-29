#!/usr/bin/env python3
"""Gate 1 for groups#show with stream items, and the group's Registered
Services page with none listed. groups#show (announcements and topics in
the group): both members (author and reader), the teacher, a classmate
outside the group (refused) and a group without items. Same DB for both
servers; diffs status, headers, the page DOM and ENV, without the
layout's cookie-consent script and empty ENV trailer (see pagediff),
and with ENV.group's keys as a set: on a group's first view Rails'
`@group.as_json` lists some attributes first (in-memory order, no write). Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for name, gid, who in [("author", "group", "s1"), ("reader", "group", "s2"), ("teacher", "group", "teacher"),
                       ("outsider", "group", "outsider"), ("empty", "empty", "s1")]:
    total += 1
    ok += compare(name, f"/groups/{s[gid]}", s[who], True, layout_gap=True, sorted_env=("group",))
    total += 1
    ok += compare(name + " again", f"/groups/{s[gid]}", s[who], True, layout_gap=True, sorted_env=("group",))
# `context#roster_user_services` on a group, with no services anywhere
for name, gid, who, served in [("services member", "group", "s1", True), ("services teacher", "group", "teacher", True),
                               ("services outsider", "group", "outsider", False)]:
    total += 1
    ok += compare(name, f"/groups/{s[gid]}/user_services", s[who], served, layout_gap=True, sorted_env=("group",))
# the course page shares its view
total += 1
ok += compare("course services teacher", f"/courses/{s['course']}/user_services", s["teacher"], True, layout_gap=True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
