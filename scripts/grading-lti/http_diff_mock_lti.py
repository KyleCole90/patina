#!/usr/bin/env python3
"""Gate 1: POST /test/mock_lti/login and GET/POST /api/lti/authorize_redirect."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NR)


def send(base, method, path, data=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    body = None
    if data is not None:
        body = urllib.parse.urlencode(data).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = opener.open(urllib.request.Request(base + path, data=body, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    b = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="T"', r.read().decode())
    return r.status, r.headers.get("Location"), r.headers.get("Content-Type"), b


oidc = lambda hint: [("client_id", "123"), ("login_hint", "lh 1"), ("lti_message_hint", hint), ("nonce", "jkl"),
                     ("prompt", "none"), ("redirect_uri", "http://localhost/test/mock_lti/ui?a=b~c"),
                     ("response_mode", "form_post"), ("response_type", "id_token"), ("scope", "openid"), ("state", "asdf"), ("extra", "x")]
cases = [
    ("login", "POST", "/test/mock_lti/login", [("login_hint", "abc"), ("lti_message_hint", "x.y.z"), ("iss", "i")]),
    ("login_no_hints", "POST", "/test/mock_lti/login", []),
    ("redirect_post_port", "POST", "/api/lti/authorize_redirect", oidc(s["hints"]["with_port"])),
    ("redirect_get_noport", "GET", "/api/lti/authorize_redirect?" + urllib.parse.urlencode(oidc(s["hints"]["no_port"])), None),
    ("redirect_partial", "POST", "/api/lti/authorize_redirect", [("lti_message_hint", s["hints"]["with_port"]), ("scope", "openid")]),
]
same = 0
for name, m, p, d in cases:
    a, b = send(rails, m, p, d), send(rust, m, p, d)
    if a != b:
        print(f"DIFF {name}\n  rails {json.dumps(a)[:1500]}\n  rust  {json.dumps(b)[:1500]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
