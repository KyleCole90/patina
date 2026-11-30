#!/usr/bin/env python3
"""Wave 14: observees destroy with linked observer enrollments. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
pid, pps = S["parent"]
cases = [
    ("self removes s1", "DELETE", f"/api/v1/users/{pid}/observees/{S['s1']}", pps),
    ("again 404", "DELETE", f"/api/v1/users/{pid}/observees/{S['s1']}", pps),
    ("admin removes s2", "DELETE", f"/api/v1/users/{pid}/observees/{S['s2']}", S["admin"]),
]
out = []
for name, meth, path, who in cases:
    st, ct, body = send(base, meth, path, who, host="www.example.com")
    body = re.sub(r'"id":\d+', '"id":"X"', body)
    body = re.sub(r'"created_at":"[^"]*"', '"created_at":"T"', body)
    out.append([name, [st, ct, body]])
print(json.dumps(out))
