#!/usr/bin/env python3
"""Wave 14: user_profile locale and user_services, users#update time_zone.
Fresh setup per side; ids, uuids and timestamps normalized."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
def norm(body):
    try: j = json.loads(body)
    except ValueError: return body
    s = json.dumps(j, sort_keys=True)
    s = re.sub(r'user_[A-Za-z0-9]{20,}', "user_UUID", s)
    s = re.sub(r'"(id|lti_user_id)": (\d+|"[^"]*")', r'"\1": "X"', s)
    s = re.sub(r'"(created_at|updated_at)": "[^"]*"', r'"\1": "T"', s)
    return s
P = lambda uid: f"/api/v1/users/{uid}/profile"
cases = [
    ("es own", "GET", P("self"), S["es"][1], None),
    ("bad locale own", "GET", P("self"), S["bad"][1], None),
    ("plain services own", "GET", P("self") + "?include[]=user_services", S["plain"][1], None),
    ("plain services admin", "GET", P(S["plain"][0]) + "?include[]=user_services&include[]=links", S["admin"][1], None),
    ("es seen by admin", "GET", P(S["es"][0]), S["admin"][1], None),
    ("tz Tijuana", "PUT", f"/api/v1/users/{S['plain'][0]}", S["admin"][1], {"user[time_zone]": "Tijuana"}),
    ("tz Hawaii", "PUT", f"/api/v1/users/{S['plain'][0]}", S["admin"][1], {"user[time_zone]": "Hawaii"}),
    ("tz read back", "GET", f"/api/v1/users/{S['plain'][0]}?include[]=time_zone", S["admin"][1], None),
    ("tz bogus", "PUT", f"/api/v1/users/{S['plain'][0]}", S["admin"][1], {"user[time_zone]": "Narnia"}),
]
out = []
for name, meth, path, who, form in cases:
    st, ct, body = send(base, meth, path, who, form, host="www.example.com")
    out.append([name, [st, ct, norm(body)]])
print(json.dumps(out))
