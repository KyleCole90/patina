#!/usr/bin/env python3
"""Wave 13 gate 1: PUT /profile (profile#update) as the settings form sends it
(XHR POST, _method=PUT). Fresh setup per side; prints [name, [status, body]]."""
import json, re, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
IDS = {str(v): k for k, v in S.items()}

def scrub(v):
    if isinstance(v, dict):
        return {k: ("T" if k in ("updated_at", "created_at", "last_logged_out") else "U" if k in ("uuid", "lti_id", "lti_context_id") else scrub(x)) for k, x in v.items()}
    if isinstance(v, list): return [scrub(x) for x in v]
    if isinstance(v, int) and str(v) in IDS: return IDS[str(v)]
    if isinstance(v, int) and k_is_id(v): return "ID"
    return v

def k_is_id(v): return v > 1000

def req(who, form, accept="application/json, text/javascript, */*; q=0.01"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(who)}
    r = urllib.request.Request(base + "/profile", data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except Exception: body = body[:300]
    return [r.status, scrub(body)]

base_form = {"_method": "PUT", "user[short_name]": "Walter White", "user[sortable_name]": "White, Walter",
             "user[time_zone]": "UTC", "user[locale]": "", "user[subscribe_to_emails]": "0"}
def f(**kw):
    d = dict(base_form); d.update({k.replace("__", "[").replace("_X", "]") if False else k: v for k, v in kw.items()}); return d
ps = S["ps"]
cases = [
    ("edit full name", f(**{"user[name]": "new user name"})),
    ("edit display name", f(**{"user[name]": "new user name", "user[short_name]": "test name"})),
    ("blank sortable", f(**{"user[name]": "Heisen Berg", "user[sortable_name]": ""})),
    ("default email", f(**{"user[name]": "Heisen Berg", "default_email_id": str(S["cc2"])})),
    ("wrong old password", f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": str(ps),
                                "pseudonym[old_password]": "wrongoldpassword", "pseudonym[password]": "newpassword", "pseudonym[password_confirmation]": "newpassword"})),
    ("too short", f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": str(ps),
                       "pseudonym[old_password]": "asdfasdf", "pseudonym[password]": "ab12", "pseudonym[password_confirmation]": "ab12"})),
    ("too long", f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": str(ps),
                      "pseudonym[old_password]": "asdfasdf", "pseudonym[password]": "a" * 256, "pseudonym[password_confirmation]": "a" * 256})),
    ("change password", f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": str(ps),
                             "pseudonym[old_password]": "asdfasdf", "pseudonym[password]": "newpassword", "pseudonym[password_confirmation]": "newpassword"})),
    ("no change", f(**{"user[name]": "Heisen Berg"})),
]
out = [[n, req(ps, form)] for n, form in cases]
out.append(["pre_registered user", req(S["pv"], f(**{"user[name]": "J P"}))])
out.append(["missing password_id", req(ps, f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": "999999999",
                                             "pseudonym[old_password]": "x"}))])
out.append(["pronouns not admin", req(ps, f(**{"user[name]": "Heisen Berg", "user[pronouns]": "She/Her"}))])
out.append(["pronouns admin", req(S["adm"], f(**{"user[name]": "Ad Min", "user[short_name]": "Ad Min", "user[sortable_name]": "Min, Ad", "user[pronouns]": "He/Him"}))])
out.append(["pronouns bogus admin", req(S["adm"], f(**{"user[name]": "Ad Min", "user[short_name]": "Ad Min", "user[sortable_name]": "Min, Ad", "user[pronouns]": "Xe/Xir"}))])
# another user's login id is not ours
out.append(["other pseudonym", req(ps, f(**{"user[name]": "Heisen Berg", "pseudonym[change_password]": "1", "pseudonym[password_id]": str(S["pv"]),
                                             "pseudonym[old_password]": "asdfasdf", "pseudonym[password]": "newpassword2", "pseudonym[password_confirmation]": "newpassword2"}))])
print(json.dumps(out))
