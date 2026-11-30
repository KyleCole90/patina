#!/usr/bin/env python3
"""Wave 14: POST /api/v1/users/self/pandata_events_token. Fresh setup per side."""
import json, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
P = "/api/v1/users/self/pandata_events_token"
cases = [
    ("ios key", S["token"], None, {"app_key": "IOS_key"}),
    ("wrong key", S["token"], None, {"app_key": "IOS_not_right"}),
    ("no key", S["token"], None, {}),
    ("unauthorized dk", S["other_token"], None, {"app_key": "IOS_key"}),
    ("session not token", None, S["pseudonym"], {"app_key": "IOS_key"}),
    ("logged out", None, None, {"app_key": "IOS_key"}),
]
out = []
for name, tok, who, form in cases:
    st, ct, body = send(base, "POST", P, who, form, token=tok, host="www.example.com")
    out.append([name, [st, ct, body]])
print(json.dumps(out))
