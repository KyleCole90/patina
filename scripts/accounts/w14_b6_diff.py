#!/usr/bin/env python3
import os, sys; sys.path.insert(0, os.path.dirname(__file__))
from w14_lib import S, run
a = S["account_id"]; J = "application/json"
d = lambda name, who, uid: (name, who, f"/api/v1/accounts/{a}/users/{uid}", "DELETE", None, J)
run([
    d("other user (no rights)", "other", S["u_stu"]),
    d("unknown sis id", "admin", "sis_user_id:nope"),
    d("user outside the account", "admin", S["u_far"]),
    d("admin removes student", "admin", S["u_stu"]),
    d("admin removes by sis id", "admin", "sis_user_id:12345"),
    d("group member (Rails)", "admin", S["u_grp"]),
    d("admin removes itself", "self_admin", S["u_self"]),
    d("removed admin again", "admin", S["u_stu"]),
])
