#!/usr/bin/env python3
"""Wave 14: observees create with linked enrollments. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
pid, pps = S["parent"]
out = []
for name, code in (("kid root courses", S["code"]), ("kid2 sub course", S["code2"]), ("kid again", S["code"])):
    st, ct, body = send(base, "POST", f"/api/v1/users/{pid}/observees", pps, {"pairing_code": code}, host="www.example.com")
    body = re.sub(r'"id":\d+', '"id":"X"', body)
    body = re.sub(r'"created_at":"[^"]*"', '"created_at":"T"', body)
    body = re.sub(r'"observation_link_root_account_ids":\[\d+\]', '"observation_link_root_account_ids":["R"]', body)
    out.append([name, [st, ct, body]])
print(json.dumps(out))
