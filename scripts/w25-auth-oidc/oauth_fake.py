import base64, hashlib, hmac, json, ssl, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOSTS = "accounts.google.com www.googleapis.com login.microsoftonline.com appleid.apple.com github.com api.github.com www.linkedin.com api.linkedin.com clever.com api.clever.com graph.facebook.com".split()


def jwt(provider, nonce, scenario="ok"):
    def enc(b):
        return base64.urlsafe_b64encode(b).strip(b"=")
    issuer = {"google": "https://accounts.google.com", "microsoft": "https://login.microsoftonline.com/tenant/v2.0",
              "apple": "https://appleid.apple.com"}[provider]
    aud = {"google": "g-client", "microsoft": "ms-client", "apple": "a-client"}[provider]
    claims = dict(aud=aud, iss=issuer, iat=1796903990, exp=1796904300, nonce=nonce, sub=provider+".user", oid="oid", tid="tenant", hd="example.edu")
    if scenario == "wrong":
        claims["nonce"] = "other"
    msg = enc(b'{"alg":"HS256","typ":"JWT"}') + b"." + enc(json.dumps(claims).encode())
    return (msg + b"." + enc(hmac.new(b"s", msg, hashlib.sha256).digest())).decode()


class Handler(BaseHTTPRequestHandler):
    def answer(self, data, status=200):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(json.dumps(data).encode())))
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_POST(self):
        params = urllib.parse.parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        scenario, _, nonce = params["code"][0].partition("~")
        if scenario == "reject":
            return self.answer({"error": "invalid_grant"}, 400)
        result = {"access_token": scenario}
        provider = {"/o/oauth2/token": "google", "/common/oauth2/v2.0/token": "microsoft"}.get(self.path)
        if provider:
            result["id_token"] = jwt(provider, nonce, scenario)
        self.answer(result)

    def do_GET(self):
        path = self.path.split("?")[0]
        if path in ("/auth/keys", "/oauth2/v3/certs"):
            return self.answer({"keys": []})
        if path == "/v3.0/me":
            return self.answer({"data": {"id": "student"}})
        if path == "/v3.0/users/student":
            return self.answer({"data": {"id": "clever.user", "roles": {"student": {"sis_id": "sis"}}, "district": "district"}})
        if path == "/v2/me":
            return self.answer({"id": "linkedin.user", "firstName": {"localized": {"en_US": "Lin"}}, "lastName": {"localized": {"en_US": "Kid"}}})
        if path == "/user":
            return self.answer({"id": "github.user", "login": "dev"})
        if path == "/me":
            return self.answer({"id": "facebook.user"})
        self.answer({"error": "unexpected"}, 404)


if __name__ == "__main__":
    server = ThreadingHTTPServer(("", 443), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("/cert.pem", "/key.pem")
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.serve_forever()
