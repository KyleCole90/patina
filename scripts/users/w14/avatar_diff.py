#!/usr/bin/env python3
"""Wave 14: users#report_avatar_image and update_avatar_image for a user
named "User". Fresh setup per side."""
import json, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
T = S["targets"]
out = []
cases = [
    ("report t0 student", "POST", f"/images/users/{T[0]}/report", S["student"], {}),
    ("report t0 again", "POST", f"/images/users/{T[0]}/report", S["student"], {}),
    ("report t1 nobody", "POST", f"/images/users/{T[1]}/report", None, {}),
    ("remove t2 teacher", "POST", f"/images/users/{T[2]}", S["teacher"], {"_method": "put", "avatar[state]": "none"}),
    ("lock t3 teacher", "PUT", f"/images/users/{T[3]}", S["teacher"], {"avatar[state]": "locked"}),
    ("remove t3 student refused", "POST", f"/images/users/{T[3]}", S["student"], {"_method": "put", "avatar[state]": "none"}),
    ("report odd", "POST", f"/images/users/{S['odd']}/report", S["student"], {}),
    ("report mail", "POST", f"/images/users/{S['mail']}/report", S["student"], {}),
]
for name, meth, path, who, form in cases:
    st, ct, body = send(base, meth, path, who, form)
    try:
        j = json.loads(body)
        if isinstance(j, dict):
            for k in list(j):
                if k.endswith("_at") and j[k]: j[k] = "T"
                if k in ("id", "lti_id", "uuid", "root_account_ids"): j[k] = "X"
        body = j
    except ValueError: pass
    out.append([name, [st, ct, body]])
print(json.dumps(out))
