#!/usr/bin/env python3
import os, sys; sys.path.insert(0, os.path.dirname(__file__))
from w14_lib import S, run
J = "application/json"
put = lambda acct, body: (f"/api/v1/accounts/{acct}", "PUT", {"account": body}, J)
run([
    ("lim moves own account (no rights on parent)", "lim", *put(S["limacct"], {"parent_account_id": S["a2"]})),
    ("move sub to a2", "admin", *put(S["sub"], {"parent_account_id": S["a2"]})),
    ("move sub back by sis id", "admin", *put(S["sub"], {"parent_account_id": "sis_account_id:sis1"})),
    ("move to deleted", "admin", *put(S["locked"], {"parent_account_id": S["gone"]})),
    ("move root", "admin", *put(S["a1"], {"parent_account_id": S["sub"]})),
    ("move into own child", "admin", *put(S["sub"], {"parent_account_id": S["child"]})),
    ("move with course", "admin", *put(S["withcourse"], {"parent_account_id": S["a2"]})),
    ("domain root: move dsub by sis id", "admin", *put(S["dsub"], {"parent_account_id": "sis_account_id:dsis"})),
    ("domain root: move dsub back by id", "admin", *put(S["dsub"], {"parent_account_id": S["droot"]})),
    ("move locked + name", "admin", *put(S["locked"], {"parent_account_id": S["a1"], "name": "unlocked"})),
])
