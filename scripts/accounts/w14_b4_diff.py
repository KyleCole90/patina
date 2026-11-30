#!/usr/bin/env python3
import os, sys; sys.path.insert(0, os.path.dirname(__file__))
from w14_lib import S, run
a, o, m = S["account_id"], S["other"], S["mon"]
run([
    ("apps other root", "admin", f"/accounts/{o}/apps"),
    ("apps manage other root", "admin", f"/accounts/{o}/apps/manage"),
    ("apps monitor", "admin", f"/accounts/{m}/apps/monitor"),
    ("apps default root", "admin", f"/accounts/{a}/apps"),
    ("apps deep path", "admin", f"/accounts/{a}/apps/configurations/123"),
    ("apps sub account", "admin", f"/accounts/{S['sub']}/apps"),
    ("apps student", "stu", f"/accounts/{a}/apps"),
    ("apps logged out", None, f"/accounts/{a}/apps"),
])
