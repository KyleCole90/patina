#!/usr/bin/env python3
"""Gate 1 for context#prior_users with prior enrollments (rows, emails,
roles, score links, ordering), plus the cases that stay on Rails (a second
page of users, a page param) and a refused active student. Same DB for both
servers. Usage: http_diff.py SLOT"""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")
cases = [
    ("teacher", f"/courses/{s['course']}/users/prior", s["teacher"], True),
    ("refused student", f"/courses/{s['course']}/users/prior", s["student"], True),
    ("21 users", f"/courses/{s['big']}/users/prior", s["teacher"], False),
    ("page param", f"/courses/{s['course']}/users/prior?page=1", s["teacher"], False),
]
ok = sum(compare(*c) for c in cases)
print(f"{ok}/{len(cases)} identical")
sys.exit(ok != len(cases))
