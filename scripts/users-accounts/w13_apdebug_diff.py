#!/usr/bin/env python3
"""Wave 13 gate 1: authentication provider debugging (start via POST
_method=put, refresh via GET, stop via POST _method=delete), as the admin
auth providers page sends them, with values written to the Redis keys."""
import json, os, socket, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
DB = os.environ.get("PARALLEL_INDEX", "5")
def redis(*args):
    s = socket.create_connection(("redis", 6379), timeout=10)
    def cmd(a):
        s.sendall(("*%d\r\n" % len(a) + "".join("$%d\r\n%s\r\n" % (len(x.encode()), x) for x in a)).encode())
        return s.recv(65536)
    cmd(["SELECT", DB]); r = cmd(list(args)); s.close(); return r
def req(who, method, path, form=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(S[who])}
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode("utf-8", "replace")
    try: b = json.loads(b)
    except Exception: b = b[:200]
    return [r.status, b]
a = S["account_id"]
p = lambda id: f"/accounts/{a}/authentication_providers/{id}/debugging"
out = []
out.append(["student start", req("stu", "POST", p(S["saml"]), {"_method": "put"})])
out.append(["show before start", req("admin", "GET", p(S["saml"]))])
out.append(["start saml", req("admin", "POST", p(S["saml"]), {"_method": "put"})])
out.append(["show saml", req("admin", "GET", p(S["saml"]))])
for k, v in [("request_id", "r1"), ("to_idp_xml", "<b>&'x\""), ("idp_in_response_to", "abc"), ("logged_in_user_id", "42")]:
    redis("SET", f"auth_provider_debugging/{S['saml']}/{k}", v)
out.append(["show saml values", req("admin", "GET", p(S["saml"]))])
out.append(["stop saml", req("admin", "POST", p(S["saml"]), {"_method": "delete"})])
out.append(["redis after stop", redis("KEYS", f"auth_provider_debugging/{S['saml']}/*").decode()])
out.append(["show after stop", req("admin", "GET", p(S["saml"]))])
out.append(["start cas", req("admin", "PUT", p(S["cas"]))])
out.append(["stop cas", req("admin", "DELETE", p(S["cas"]))])
redis("DEL", *[f"auth_provider_debugging/{S[x]}/{k}" for x in ("saml", "cas") for k in ("debugging", "request_id", "to_idp_xml", "idp_in_response_to", "logged_in_user_id")])
print(json.dumps(out))
