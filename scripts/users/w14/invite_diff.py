#!/usr/bin/env python3
"""Wave 14: users#invite_users. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
payload = {"users": [{"email": "new@example.com", "name": "New Person", "extra": 1}, {"email": "OLD@example.com"}, {"name": "no email"}, {"email": "  "},
                      {"email": "zuser@example.com", "name": "Z User"}, {"email": "yuser@example.com"},
                      {"email": "xuser@example.com", "name": "User, X"}, {"email": "w@example.com", "name": "Al B. Cee Jr."}]}
st, ct, body = send(base, "POST", f"/courses/{S['course']}/invite_users", S["teacher"], json_body=payload)
body = re.sub(r'"(id|user_id|account_id)":\d+', r'"\1":"X"', body)
body = re.sub(r'"user_token":"[^"]*"', '"user_token":"T"', body)
st2, ct2, body2 = send(base, "POST", f"/courses/{S['course']}/invite_users", S["student"], json_body={"users": [{"email": "x@example.com"}]})
print(json.dumps([["invite", [st, ct, body]], ["student refused", [st2, ct2, body2]]]))
