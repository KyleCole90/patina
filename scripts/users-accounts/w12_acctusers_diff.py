#!/usr/bin/env python3
"""Wave 12 Gate 1: GET /api/v1/accounts/:id/users default-order sorts and bookmarked sort=id, Rails vs Rust."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P, A, TOK = S["pseudonyms"], S["root"], S["token"]

def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who == "token": h["Authorization"] = f"Bearer {TOK}"
    elif who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, r.headers.get("link"), body

U = f"/api/v1/accounts/{A}/users"
CASES = [("admin", f"{U}?page=1&per_page=2&search_term=testuser&include%5B%5D=avatar_url&sort=sortable_name"),
         ("admin", f"{U}?sort=sortable_name&order=desc"),
         ("token", f"{U}?search_term=testuser&sort=id&per_page=1"),
         ("token", f"{U}?sort=id&page=1&per_page=2"),
         ("token", f"{U}?sort=id&page=2&per_page=1"),
         ("token", f"{U}?sort=id&order=desc&per_page=3"),
         ("token", f"{U}?sort=id&page=bookmark:bm90anNvbg&per_page=2"),
         ("admin", f"{U}?temporary_enrollment_recipients=true&temporary_enrollment_providers=true"),
         ("admin", f"{U}?temporary_enrollment_recipients=true"),
         ("admin", f"{U}?temporary_enrollment_providers=true"),
         ("admin", f"{U}?temporary_enrollment_providers=true&enrollment_type=teacher"),
         ("admin", f"/api/v1/users/{S['gone']}"),
         ("admin", f"/api/v1/users/{S['gone']}?include%5B%5D=last_login&include%5B%5D=uuid"),
         ("student", f"/api/v1/users/{S['gone']}"),
         ("admin", f"{U}?search_term=a"),
         ("admin", f"{U}?search_term=%20a"),
         ("admin", f"{U}?search_term=testuser&sort=sis_id"),
         ("admin", f"{U}?search_term=testuser&sort=sis_id&order=desc"),
         ("admin", f"{U}?search_term=Bravo&sort=sis_id"),
         ("admin", f"{U}?sort=integration_id&search_term=testuser"),
         ("admin", f"{U}?sort=integration_id&search_term=testuser&order=desc"),
         ("student", f"{U}?sort=sortable_name")]
same = 0
for who, path in CASES:
    a, b = get(rails, path, who), get(rust, path, who)
    if who == "token" and isinstance(a[2], list):
        # follow next links for the bookmarked case too
        pass
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(a)[:1500]}\n  rust ={json.dumps(b)[:1500]}")
# walk the bookmark chain on both sides
for base, tag in ((rails, "rails"), (rust, "rust")):
    pass
def chain(base):
    out, path = [], f"{U}?search_term=testuser&sort=id&per_page=1"
    for _ in range(5):
        st, link, body = get(base, path, "token")
        out.append((st, link, body))
        nxt = [l for l in (link or "").split(",") if 'rel="next"' in l]
        if not nxt: break
        path = nxt[0].split(">")[0].lstrip("<").replace(base, "").replace("http://127.0.0.1:3000", "")
    return out
ca, cb = chain(rails), chain(rust)
ok = ca == cb; same += ok
print(("SAME " if ok else "DIFF ") + f"bookmark chain ({len(ca)} pages)")
if not ok:
    for i, (x, y) in enumerate(zip(ca, cb)):
        if x != y: print(f"  page {i}: rails={json.dumps(x)[:900]}\n          rust ={json.dumps(y)[:900]}")
    if len(ca) != len(cb): print(f"  pages rails={len(ca)} rust={len(cb)}; extra rails page: {json.dumps(ca[len(cb):])[:900]}")
print(f"{same}/{len(CASES) + 1} identical")
