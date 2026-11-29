#!/usr/bin/env python3
"""Wave 13 gate 1: POST /api/v1/accounts/:id/self_registration
(users#create_self_registered_user) as users_api_spec sends it, by an
admin (whose login Rails ignores: load_user is skipped) and by nobody."""
import json, re, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
a = S["account_id"]

def scrub(v, k=None):
    if isinstance(v, dict): return {kk: scrub(x, kk) for kk, x in v.items()}
    if isinstance(v, list): return [scrub(x) for x in v]
    if k in ("id", "created_at", "updated_at", "uuid", "lti_id", "lti_context_id", "root_account_id", "user_id", "pseudonym_id", "account_id", "confirmation_code", "last_request_at", "account_uuid"): return "X"
    return v

def req(who, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(who)
    r = urllib.request.Request(f"{base}/api/v1/accounts/{a}/self_registration", data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except Exception: body = body[:300]
    return [r.status, scrub(body), # Rails also hands a cookie-less client log_session_id (allowed, w12)
            sorted(c.split("=")[0] for c in r.headers.get_all("Set-Cookie") or [] if not c.startswith("log_session_id="))]

cases = [
    ("email pseudonym required", S["admin"], {"user[name]": "Test User", "user[terms_of_use]": "1", "pseudonym[unique_id]": "invalid"}),
    ("terms required", None, {"user[name]": "Test User", "pseudonym[unique_id]": "test@example.com"}),
    ("no unique id", S["admin"], {"user[name]": "Test User", "user[terms_of_use]": "1", "pseudonym[password]": "password123"}),
    ("valid", S["admin"], {"user[name]": "Test User", "user[terms_of_use]": "1", "pseudonym[unique_id]": "test@example.com"}),
    ("cc address", None, {"user[name]": "Test User2", "user[terms_of_use]": "1", "pseudonym[unique_id]": "test@test.com",
                          "pseudonym[password]": "password123", "communication_channel[address]": "test2@example.com"}),
]
print(json.dumps([[n, req(w, f)] for n, w, f in cases]))
