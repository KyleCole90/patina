"""Fake OpenID Connect provider for the w24 OIDC gate.

The code names a scenario and carries the nonce: `<scenario>~<nonce>`.
Clients: oidc-c (basic auth, secret sek), oidc-p (post auth, secret pek),
oidc-u (post auth by default, secret uek, userinfo).
"""
import base64, hashlib, hmac, json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ISS = "http://w24-idp-1:8080"
T = 1796904000
SECRETS = {"oidc-c": "sek", "oidc-p": "pek", "oidc-u": "uek"}
USERINFO = {}


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(claims, key, alg="HS256"):
    head = b64(json.dumps({"typ": "JWT", "alg": alg}).encode())
    body = b64(json.dumps(claims).encode())
    inp = f"{head}.{body}"
    if alg == "none":
        return inp + "."
    if alg == "RS256":
        return inp + "." + b64(b"not-a-signature")
    sig = hmac.new(key.encode(), inp.encode(), hashlib.sha256).digest()
    return inp + "." + b64(sig)


class H(BaseHTTPRequestHandler):
    def send(self, status, body, ctype="application/json"):
        data = body if isinstance(body, bytes) else (json.dumps(body) if not isinstance(body, str) else body).encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.startswith("/cas/proxyValidate"):
            q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query))
            sys.stderr.write(f"cas {q}\n")
            return self.cas(q.get("ticket", "").partition("~")[0], q.get("service", ""))
        if self.path.startswith("/userinfo"):
            tok = (self.headers.get("Authorization") or "").removeprefix("Bearer ")
            sc, info = USERINFO.get(tok, ("", None))
            if sc == "uinfo_500":
                return self.send(500, {"error": "server_error"})
            if info is None:
                return self.send(401, {"error": "invalid_token"})
            return self.send(200, info)
        self.send(404, {"error": "not_found"})

    def cas(self, sc, service):
        ns = 'xmlns:cas="http://www.yale.edu/tp/cas"'
        ok = lambda user: f"<cas:serviceResponse {ns}>\n  <cas:authenticationSuccess>\n    <cas:user>{user}</cas:user>\n  </cas:authenticationSuccess>\n</cas:serviceResponse>\n"
        if service not in ("http://www.example.com/login/cas", ) and not service.startswith("http://www.example.com/login/cas/"):
            return self.send(200, f"<cas:serviceResponse {ns}><cas:authenticationFailure code=\"INVALID_SERVICE\">bad service</cas:authenticationFailure></cas:serviceResponse>", "text/xml")
        body = {
            "ok": ok("cas.user"),
            "spaced": ok("  cas.user\n"),
            "unattached": ok("cas.plain"),
            "other": ok("cas.other"),
            "unknown": ok("nobody"),
            "gone": ok("cas.gone"),
            "nouser": f"<cas:serviceResponse {ns}><cas:authenticationSuccess><cas:attributes/></cas:authenticationSuccess></cas:serviceResponse>",
            "fail": f"<cas:serviceResponse {ns}><cas:authenticationFailure code=\"INVALID_TICKET\">Ticket not recognized</cas:authenticationFailure></cas:serviceResponse>",
            "blank": "",
            "garbage": "<<<not xml",
            "noroot": "<foo/>",
            "v1yes": "yes\ncas.user\n",
            "v1no": "no\n\n",
        }.get(sc)
        if sc == "err500":
            return self.send(500, "boom", "text/plain")
        if sc == "s422":
            return self.send(422, ok("cas.user"), "text/xml")
        if sc == "s404":
            return self.send(404, ok("cas.user"), "text/xml")
        return self.send(200, body if body is not None else ok(sc), "text/xml")

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        form = dict(urllib.parse.parse_qsl(self.rfile.read(n).decode()))
        sys.stderr.write(f"token {self.headers.get('Authorization')} {form}\n")
        auth = self.headers.get("Authorization") or ""
        client = None
        if auth.startswith("Basic "):
            cid, _, sec = base64.b64decode(auth[6:]).decode().partition(":")
            if SECRETS.get(cid) == sec and cid == "oidc-c":
                client = cid
        elif SECRETS.get(form.get("client_id")) == form.get("client_secret") and form.get("client_id") != "oidc-c":
            client = form["client_id"]
        if client is None:
            return self.send(401, {"error": "invalid_client", "error_description": "Client authentication failed"})
        if form.get("grant_type") != "authorization_code" or form.get("redirect_uri") != "http://www.example.com/login/oauth2/callback":
            return self.send(400, {"error": "invalid_request"})
        sc, _, nonce = form.get("code", "").partition("~")
        key = SECRETS[client]
        c = {"iss": ISS, "aud": client, "iat": T, "exp": T + 86400 * 365 * 50, "nonce": nonce, "sub": "oidc.user"}
        alg = "HS256"
        if sc == "sid":
            c.update(sid="sid-1", **{"https://instructure.com/claims/post_login_redirect": "/courses"})
        elif sc == "rd_login":
            c["https://instructure.com/claims/post_login_redirect"] = "/login/canvas"
        elif sc == "rd_ext":
            c["https://instructure.com/claims/post_login_redirect"] = "http://evil.example.com/x"
        elif sc == "unknown":
            c["sub"] = "nobody"
        elif sc == "nosub":
            del c["sub"]
        elif sc == "upper":
            c["sub"] = "OIDC.User"
        elif sc in ("mfa", "gone", "susp"):
            c["sub"] = f"oidc.{sc}"
        elif sc == "badaud":
            c["aud"] = "other"
        elif sc == "audarr":
            c["aud"] = ["x", client]
        elif sc == "audarr_bad":
            c["aud"] = ["x", "y"]
        elif sc == "badiss":
            c["iss"] = "http://evil"
        elif sc == "badnonce":
            c["nonce"] = "zzz"
        elif sc == "missing":
            del c["iat"], c["exp"]
        elif sc == "missing1":
            del c["iat"]
        elif sc == "none":
            alg = "none"
        elif sc == "rs":
            alg = "RS256"
        elif sc == "badsig":
            key = "wrong"
        elif sc == "expired":
            c["exp"] = T - 10
        elif sc == "err400":
            return self.send(400, {"error": "invalid_grant", "error_description": "Bad code"})
        elif sc == "err500text":
            return self.send(500, "boom", "text/plain")
        elif sc == "empty":
            return self.send(200, {})
        elif sc == "text200":
            return self.send(200, "nope", "text/plain")
        elif sc == "notoken":
            return self.send(200, {"foo": "bar"})
        elif sc == "garbage":
            return self.send(200, {"access_token": "a", "id_token": "garbage"})
        elif sc == "noid":
            return self.send(200, {"access_token": "plain-token"})
        if client == "oidc-u":
            info = {"sub": c["sub"], "email": "oidc.mail@example.com"}
            if sc == "uinfo_other":
                info["sub"] = "someone"
            USERINFO["ua-" + nonce] = (sc, info)
            return self.send(200, {"access_token": "ua-" + nonce, "token_type": "Bearer", "id_token": jwt(c, key, alg)})
        return self.send(200, {"accessToken": "at-" + nonce, "token_type": "Bearer", "id_token": jwt(c, key, alg)})


ThreadingHTTPServer(("0.0.0.0", 8080), H).serve_forever()
