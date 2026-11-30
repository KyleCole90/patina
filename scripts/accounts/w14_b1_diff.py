#!/usr/bin/env python3
import os, sys; sys.path.insert(0, os.path.dirname(__file__))
from w14_lib import S, run
a, sub = S["account_id"], S["sub"]
n = {"subject": "S", "message": "M", "icon": "information"}
J = "application/json"
run([
    ("notif malformed", "admin", f"/api/v1/accounts/{a}/account_notifications", "POST",
     {"account_notification": dict(n, start_at="asdrsldkfj", end_at="invalid_date")}, J),
    ("notif one malformed", "admin", f"/api/v1/accounts/{a}/account_notifications", "POST",
     {"account_notification": dict(n, start_at="2030-01-01T00:00:00Z", end_at="nope")}, J),
    ("notif malformed student", "stu", f"/api/v1/accounts/{a}/account_notifications", "POST",
     {"account_notification": dict(n, start_at="x", end_at="y")}, J),
    # pages first: a root with custom services makes the shell fall back
    ("groups slash admin", "admin", f"/accounts/{a}/groups/"),
    ("groups slash student", "stu", f"/accounts/{a}/groups/"),
    ("groups no slash", "admin", f"/accounts/{a}/groups"),
    ("admin_tools site admin", "site_admin", f"/accounts/{a}/admin_tools"),
    ("admin_tools site no read_messages", "site_lim", f"/accounts/{a}/admin_tools"),
    ("admin_tools root admin", "admin", f"/accounts/{a}/admin_tools"),
    ("lp categories admin", "admin", f"/api/v1/accounts/{a}/learn_platform/products_categories", "GET", None, J),
    ("lp filters admin", "admin", f"/api/v1/accounts/{a}/learn_platform/filters", "GET", None, J),
    ("lp filters logged out", None, f"/api/v1/accounts/{a}/learn_platform/filters", "GET", None, J),
    ("lp categories student bogus acct", "stu", "/api/v1/accounts/999999999/learn_platform/products_categories?lang=fr", "GET", None, J),
    ("services avatars on", "admin", f"/api/v1/accounts/{a}", "PUT", {"account": {"services": {"avatars": "1"}}}, J),
    ("services docs off + name", "admin", f"/api/v1/accounts/{a}", "PUT",
     {"account": {"name": "Renamed", "services": {"google_docs_previews": "0", "avatars": "true"}}}, J),
    ("services survey ignored", "admin", f"/api/v1/accounts/{a}", "PUT",
     {"account": {"services": {"account_survey_notifications": "1"}}}, J),
    ("services site admin survey", "site_admin", f"/api/v1/accounts/{a}", "PUT",
     {"account": {"services": {"account_survey_notifications": "1", "avatars": "no"}}}, J),
    ("services sub account", "sub_admin", f"/api/v1/accounts/{sub}", "PUT", {"account": {"services": {"avatars": "on"}}}, J),
    ("services sub admin on root", "sub_admin", f"/api/v1/accounts/{a}", "PUT", {"account": {"services": {"avatars": "1"}}}, J),
    ("services student", "stu", f"/api/v1/accounts/{a}", "PUT", {"account": {"services": {"avatars": "1"}}}, J),
])
