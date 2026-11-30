#!/usr/bin/env python3
"""Wave 14: observees create via access_token. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
pid, pps = S["parent"]
P = f"/api/v1/users/{pid}/observees"
cases = [
    ("bad token", pps, {"access_token": "Not A Valid Token"}),
    ("deleted token", pps, {"access_token": S["deleted"]}),
    ("expired token", pps, {"access_token": S["expired"]}),
    ("good self", pps, {"access_token": S["good"]}),
    ("good again", pps, {"access_token": S["good"]}),
    ("admin for parent", S["admin"], {"access_token": S["good2"]}),
    ("nobody refused", S["nobody"], {"access_token": S["good2"]}),
]
out = []
for name, who, form in cases:
    st, ct, body = send(base, "POST", P, who, form, host="www.example.com")
    body = re.sub(r'"id":\d+', '"id":"X"', body)
    body = re.sub(r'"expired_at":"[^"]*"', '"expired_at":"T"', body)
    out.append([name, [st, ct, body]])
print(json.dumps(out))
