#!/usr/bin/env python3
"""Wave 14: own /profile with name pronunciation. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send, squash
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
out = []
for who in ("a", "b", "c"):
    st, ct, body = send(base, "GET", "/profile", S[who], accept="text/html")
    m = re.search(r'<div class="ic-Profile-layout">.*?</form>', body, re.S)
    main = squash(m.group(0) if m else body[:3000])
    main = re.sub(r"/(users|images/users)/\d+", r"/\1/N", main)
    out.append([who, [st, ct, main]])
print(json.dumps(out))
