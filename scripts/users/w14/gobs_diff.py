#!/usr/bin/env python3
"""Wave 14: GET /grades as an observer. Fresh setup per side."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send, squash
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
out = []
for who in ("obs", "solo"):
    st, ct, body = send(base, "GET", "/grades", S[who], accept="text/html")
    m = re.search(r'<div id="content".*?</div>\s*</div>\s*</div>', body, re.S)
    main = squash(m.group(0) if m else body[:500])
    main = re.sub(r"/(courses|users|grades|course)/\d+", r"/\1/N", main)
    main = re.sub(r'data-enrollment-id="\d+"', 'data-enrollment-id="N"', main)
    # Rails lists `@user.enrollments.current` with no ORDER BY: sort each table's rows
    main = re.sub(r"(<table[^>]*>)(.*?)(</table>)", lambda m: m.group(1) + "".join(sorted(re.findall(r"<tr>.*?</tr>", m.group(2)))) + m.group(3), main)  # sort_rows
    out.append([who, [st, ct, main]])
print(json.dumps(out))
