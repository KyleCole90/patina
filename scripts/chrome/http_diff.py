#!/usr/bin/env python3
"""Sends the chrome group's requests (the polls and the forwarder iframe) to
the Rails and Rust test servers and reports every difference in status, body,
and the headers the frontend or browser reads. A response with Rails'
x-request-context-id came from Rails (a Rust fallback) and is counted apart.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON JWT_KEY
Run it where both servers resolve, e.g.:
  docker exec -i canvas-rust-test-server-4 python3 - URL URL "$json" KEY < http_diff.py"""
import base64, hashlib, hmac, json, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, s, key = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate", "vary", "etag"]
# The forwarder is a document in an iframe, so the browser enforces its
# frame-ancestors. On a JSON poll it has no effect, and the API layer omits
# it; help_links sets it, being outside /api/.
DOC_HEADERS = ["content-security-policy", "x-content-type-options"]


def jwt(claims, k=key, alg="HS512"):
    b = lambda x: base64.urlsafe_b64encode(x).rstrip(b"=").decode()
    head = b(json.dumps({"typ": "JWT", "alg": alg}, separators=(",", ":")).encode())
    body = b(json.dumps(claims, separators=(",", ":")).encode())
    digest = hashlib.sha512 if alg == "HS512" else hashlib.sha256
    return f"{head}.{body}." + b(hmac.new(k.encode(), f"{head}.{body}".encode(), digest).digest())


def get(base, path, headers):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", **headers}
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def session(p):
    return {"X-Canvas-Test-Pseudonym": str(s[p])}


def token(t):
    return {"Authorization": "Bearer " + s[t]}


WHO = {"anon": {}, "student": session("student_p"), "sharer": session("sharer_p"),
       "fake": session("fake_p"), "student_tok": token("student"), "sharer_tok": token("sharer"),
       "bad_tok": {"Authorization": "Bearer nope"}}
api = ["/api/v1/release_notes/unread_count", "/api/v1/release_notes/latest",
       "/api/v1/conversations/unread_count", "/api/v1/users/self/content_shares/unread_count",
       f"/api/v1/users/{s['student_id']}/content_shares/unread_count",
       f"/api/v1/users/{s['sharer_id']}/content_shares/unread_count",
       "/api/v1/users/999999/content_shares/unread_count",
       "/api/v1/conversations/unread_count?_=1700000000"]
cases = [(path, who, h) for path in api for who, h in WHO.items()]
cases += [(p, "student", {**WHO["student"], "Accept": "application/json+canvas-string-ids"}) for p in api[:4]]

host = "10.1.2.3:4567"
fwd = {"Host": host, "X-Canvas-Test-Host": host}
for name, tok in [("none", None), ("valid", jwt({"parent_domain": host})),
                  ("other parent", jwt({"parent_domain": "school.example.edu"})),
                  ("blank", " "), ("bad sig", jwt({"parent_domain": host}, k="wrong")),
                  ("garbage", "garbage"), ("hs256", jwt({"parent_domain": host}, alg="HS256")),
                  ("extra claim", jwt({"parent_domain": host, "exp": 1})),
                  ("null parent", jwt({"parent_domain": None}))]:
    q = "" if tok is None else "&token=" + urllib.request.quote(tok)
    cases.append((f"/post_message_forwarding?rev=abc-123{q}", f"fwd {name}", fwd))
cases.append(("/post_message_forwarding", "fwd no test host", {}))
cases.append(("/post_message_forwarding", "fwd session", {**fwd, **WHO["student"]}))
browser = {"Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"}
cases.append(("/post_message_forwarding?rev=abc-123&token=" + jwt({"parent_domain": host}),
              "fwd browser accept", {**fwd, **browser}))
cases.append(("/post_message_forwarding", "fwd accept any", {**fwd, "Accept": "*/*"}))
# the harness sends a CDN host; `HostUrl.cdn_host` doesn't reach javascript_path
cases.append(("/post_message_forwarding", "fwd cdn host", {**fwd, **browser, "X-Canvas-Test-Cdn-Host": "cdn.example.com"}))
cases.append(("/post_message_forwarding", "fwd xhr", {**fwd, **browser, "X-Requested-With": "XMLHttpRequest"}))
cases.append(("/post_message_forwarding?format=html", "fwd format param", {**fwd, "Accept": "*/*"}))

json_xhr = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
for who in ["anon", "student", "sharer", "fake", "student_tok"]:
    for name, h in [("json xhr", json_xhr), ("json", {"Accept": "application/json"}),
                    ("any", {"Accept": "*/*"}), ("none", {}), ("browser", browser),
                    ("html xhr", {**browser, "X-Requested-With": "XMLHttpRequest"}),
                    ("french", {**json_xhr, "Accept-Language": "fr-CA,fr;q=0.9"}),
                    ("english", {**json_xhr, "Accept-Language": "en-US,en;q=0.9"}),
                    ("test host", {**json_xhr, "X-Canvas-Test-Host": host})]:
        cases.append(("/help_links", f"help {who} {name}", {**WHO[who], **h}))
cases.append(("/help_links?format=json", "help format param", {**WHO["student"], "Accept": "*/*"}))

same = fallback = diffs = 0
for path, who, headers in cases:
    a, b = get(rails, path, headers), get(rust, path, headers)
    if (not rust_served(b[1])):
        fallback += 1
        print(f"fallback {who} {path[:90]} (rails {a[0]}, via rust {b[0]})")
        continue
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS + (DOC_HEADERS if not path.startswith("/api/") else []):
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if a[2] != b[2]:
        problems.append(f"body differs: rails {a[2][:300]!r}\n      rust  {b[2][:300]!r}")
    if "etag" in b[1]:
        c = get(rust, path, {**headers, "If-None-Match": b[1]["etag"]})
        if c[0] != 304:
            problems.append(f"rust If-None-Match gave {c[0]}")
    if problems:
        diffs += 1
        print(f"{who} {path}\n  " + "\n  ".join(problems))
    else:
        same += 1
print(f"{same} same, {diffs} differ, {fallback} fell back to Rails, of {len(cases)}")
