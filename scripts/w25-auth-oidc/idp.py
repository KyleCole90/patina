"""Fake OpenID Connect provider for the w24 OIDC gate.

The code names a scenario and carries the nonce: `<scenario>~<nonce>`.
Clients: oidc-c (basic auth, secret sek), oidc-p (post auth, secret pek),
oidc-u (post auth by default, secret uek, userinfo).
"""
import base64, hashlib, hmac, json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import os
ISS = os.environ.get("ISS", "http://w25-idp-4:8080")
T = 1796904000
SECRETS = {"oidc-c": "sek", "oidc-p": "pek", "oidc-u": "uek", "oidc-j": "jek"}
# w25: a test RSA key (kid k1) and P-256 key (kid e1); w25.rb holds their JWKS
KEYS = json.loads('''{"n": 17555117903746922425264099169097119853159915812745096060990563074892872802425995347169054666057085825588459520779234489575733072188301485924703763502876615146837697010392373474570113371277830568656117576466602484724222982944885534912025966963863038235193886728347171244904503708896476554435125083360797402491322335454771878117890419386649777446978567242810792770303007574769275781627187520028820009180183908107410078118016881716299683785454333656848827368855198383178004260837322216314482967916157923990466906214508234875785939167337191295564702679970643674527294992727998809791620815636193663947675349836806352594699, "e": 65537, "d": 2510214622716883102179747074123074899124724929945980937539904659484976830040044657687704240119809585209785600690841350802790137504848730867266629309845948191762523942717681064016392176752161830680449016006194103861403699849047303994940476485235126851626426469207664875279728830126804164635304683008904780378169769338245808117461710443671543771225106809124651417096167838725955395806025050231371837912590322744221081937056647885732967419697792436055938690110798931915340629003402292988579696432253833471693871365695891906751452090354109037807040436127484126860887303454923418611930089064008479621301520483740071442293, "ec_d": 39033510487009091501119571508541473031984871183433934250444902160051336001575, "ec_x": 44937808764473621270093267314984186771572402969809578073005268157379614792418, "ec_y": 86918029909272906641497559639491237367150612327300628649732755120005896521654}''')
P256 = (0xffffffff00000001000000000000000000000000ffffffffffffffffffffffff,
        0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551,
        (0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296,
         0x4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5))


def ec_add(a, b, p):
    if a is None:
        return b
    if b is None:
        return a
    if a[0] == b[0] and (a[1] + b[1]) % p == 0:
        return None
    if a == b:
        l = (3 * a[0] * a[0] - 3) * pow(2 * a[1], -1, p) % p
    else:
        l = (b[1] - a[1]) * pow(b[0] - a[0], -1, p) % p
    x = (l * l - a[0] - b[0]) % p
    return (x, (l * (a[0] - x) - a[1]) % p)


def ec_mul(k, pt, p):
    r = None
    while k:
        if k & 1:
            r = ec_add(r, pt, p)
        pt = ec_add(pt, pt, p)
        k >>= 1
    return r


def sign_rs256(inp):
    n, d = KEYS["n"], KEYS["d"]
    k = (n.bit_length() + 7) // 8
    t = bytes.fromhex("3031300d060960864801650304020105000420") + hashlib.sha256(inp).digest()
    em = b"\x00\x01" + b"\xff" * (k - len(t) - 3) + b"\x00" + t
    return pow(int.from_bytes(em, "big"), d, n).to_bytes(k, "big")


# Test-only P-521 key with private scalar 1. Its public point is the generator.
P521 = ((1 << 521) - 1,
        6864797660130609714981900799081393217269435300143305409394463459185543183397655394245057746333217197532963996371363321113864768612440380340372808892707005449,
        (2661740802050217063228768716723360960729859168756973147706671368418802944996427808491545080627771902352094241225065558662157113545570916814161637315895999846,
         3757180025770020463545507224491183603594455134769762486694567779615544477440556316691234405012945539562144444537289428522585666729196580810124344277578376784))


def sign_ec(inp, curve, digest, private):
    import secrets
    p, q, g = curve
    size = (p.bit_length() + 7) // 8
    z = int.from_bytes(digest(inp).digest(), "big")
    while True:
        k = secrets.randbelow(q - 1) + 1
        r = ec_mul(k, g, p)[0] % q
        s = pow(k, -1, q) * (z + r * private) % q
        if r and s:
            return r.to_bytes(size, "big") + s.to_bytes(size, "big")
USERINFO = {}
JWKS2 = {"keys": [{"kty": "RSA", "kid": "k2", "n": "AQAB", "e": "AQAB"}]}


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(claims, key, alg="HS256", kid=None):
    h = {"typ": "JWT", "alg": alg}
    if kid:
        h["kid"] = kid
    head = b64(json.dumps(h).encode())
    body = b64(json.dumps(claims).encode())
    inp = f"{head}.{body}"
    if alg == "none":
        return inp + "."
    if alg == "RS256" and kid:
        sig = sign_rs256(inp.encode())
        return inp + "." + b64(sig if key != "bad" else sig[::-1])
    if alg == "ES256":
        return inp + "." + b64(sign_ec(inp.encode(), P256, hashlib.sha256, KEYS["ec_d"]))
    if alg == "ES512":
        sig = sign_ec(inp.encode(), P521, hashlib.sha512, 1)
        return inp + "." + b64(sig if key != "bad" else sig[::-1])
    if alg == "EdDSA":
        return inp + "." + b64(bytes(64))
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
        if self.path.startswith("/v1/"):
            if self.headers.get("X-Vault-Token") != "auth-fixture-token":
                return self.send(403, {"errors": ["missing token"]})
            if self.path == "/v1/app-canvas/data/secrets":
                return self.send(200, {"data": {"data": {"recaptcha_keys": {"client_key": "auth-site-key"}}}})
            return self.send(404, {"errors": []})
        if self.path.startswith("/cas/proxyValidate"):
            q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query))
            sys.stderr.write(f"cas {q}\n")
            return self.cas(q.get("ticket", "").partition("~")[0], q.get("service", ""))
        if self.path == "/client-keys":
            return self.send(200, {"keys": [{"kty": "RSA", "kid": "k1", "e": "AQAB",
                                             "n": b64(KEYS["n"].to_bytes(256, "big"))}]})
        if self.path == "/invalid-keys":
            return self.send(200, "oops", "text/plain")
        if self.path.startswith("/jwks"):
            return self.send(200, JWKS2)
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
        attrs = lambda user, extra: f"<cas:serviceResponse {ns}><cas:authenticationSuccess><cas:user>{user}</cas:user>{extra}</cas:authenticationSuccess></cas:serviceResponse>"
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
            # wave 25: extra attributes for federation and JIT provisioning
            "cjit": attrs("cas.new", "<cas:attributes><cas:email>cas.new@example.com</cas:email>"
                          "<cas:displayName>Cas New</cas:displayName><cas:locale>fr_CA</cas:locale></cas:attributes>"),
            "cfed": attrs("cas.user", "<cas:attributes><cas:displayName>Cas Renamed</cas:displayName>"
                          "<cas:email>   </cas:email></cas:attributes>"),
            "cattr": attrs("cas.user", "<cas:attributes><cas:attribute name=\"displayName\" value=\"Named Value\"/>"
                           "</cas:attributes><cas:email>other@example.com</cas:email>"),
            "cjitnouser": f"<cas:serviceResponse {ns}><cas:authenticationSuccess><cas:attributes/></cas:authenticationSuccess></cas:serviceResponse>",
            "cfail_nocode": f"<cas:serviceResponse {ns}><cas:authenticationFailure>nope</cas:authenticationFailure></cas:serviceResponse>",
        }.get(sc)
        if sc == "err500":
            return self.send(500, "boom", "text/plain")
        if sc == "s422":
            return self.send(422, ok("cas.user"), "text/xml")
        if sc == "s404":
            return self.send(404, ok("cas.user"), "text/xml")
        return self.send(200, body if body is not None else ok(sc), "text/xml")

    def vault_login(self, payload):
        decode = base64.b64decode
        assert payload["role"] == "auth-fixture"
        assert payload["iam_http_request_method"] == "POST"
        assert decode(payload["iam_request_url"]) == b"https://sts.amazonaws.com"
        body = decode(payload["iam_request_body"])
        assert body == b"Action=GetCallerIdentity&Version=2011-06-15"
        headers = {k.lower(): v for k, v in json.loads(decode(payload["iam_request_headers"])).items()}
        assert headers["x-vault-aws-iam-server-id"] == "auth-test"
        assert headers["x-amz-security-token"] == "fake-session"
        assert headers["host"] == "sts.amazonaws.com"
        auth = dict(kv.split("=", 1) for kv in headers["authorization"].removeprefix("AWS4-HMAC-SHA256 ").split(", "))
        access, scope = auth["Credential"].split("/", 1)
        assert access == "fake-iam" and scope.endswith("/us-east-1/sts/aws4_request")
        names = auth["SignedHeaders"]
        canonical = "".join(k + ":" + headers[k].strip() + "\n" for k in names.split(";"))
        sha = lambda b: hashlib.sha256(b).hexdigest()
        request = "\n".join(["POST", "/", "", canonical, names, sha(body)])
        message = "\n".join(["AWS4-HMAC-SHA256", headers["x-amz-date"], scope, sha(request.encode())])
        key = b"AWS4fake-secret"
        for part in scope.split("/"):
            key = hmac.digest(key, part.encode(), "sha256")
        assert hmac.compare_digest(auth["Signature"], hmac.digest(key, message.encode(), "sha256").hex())
        return self.send(200, {"auth": {"client_token": "auth-fixture-token", "lease_duration": 3600}})

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        if self.path == "/aws":
            return self.vault_login(json.loads(self.rfile.read(n)))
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
        kid = None
        if sc in ("rs_ok", "rs_bad", "rs_nokid", "rs_new"):
            alg, kid = "RS256", {"rs_ok": "k1", "rs_bad": "k1", "rs_nokid": None, "rs_new": "k2"}[sc]
            if sc == "rs_bad":
                key = "bad"
            if sc == "rs_nokid":
                kid = None
                return self.send(200, {"access_token": "a", "id_token": jwt(c, key, "RS256", "")})
        elif sc in ("es512", "es512_bad"):
            alg, kid = "ES512", "p521"
            if sc == "es512_bad":
                key = "bad"
        elif sc == "ed25519":
            alg, kid = "EdDSA", "ed"
        elif sc == "es_ok":
            alg, kid = "ES256", "e1"
        elif sc == "rd_default":
            c["https://instructure.com/claims/post_login_redirect"] = "http://localhost/courses?a=1"
        elif sc == "subhash":
            c["sub"] = {"sub": "oidc.user"}
        elif sc == "sidfloat":
            c["sid"] = 12.5
        elif sc == "sublist":
            c["sub"] = ["oidc.user", "x"]
        elif sc == "subnum":
            c["sub"] = 12345
        elif sc == "sidnum":
            c["sid"] = 77
        elif sc.startswith("fx-"):
            # fx-<user>-<claim>.<claim>: only the named federated claims
            _, user, keys = sc.split("-", 2)
            full = dict(email="new.person@example.com", name="Nina New", given_name="Nina", family_name="New",
                        locale="es_MX", roles="Fed Admin, Nope", sis="SIS-NEW", tz="America/Denver")
            c["sub"] = "oidc." + user
            c.update({k: full[k] for k in keys.split(".") if k in full})
        elif sc in ("jit", "fed", "jit_min", "jit_dup", "fed_sparse"):
            c["sub"] = {"jit": "oidc.new", "fed": "oidc.user", "jit_min": "oidc.min", "jit_dup": "oidc.dup", "fed_sparse": "oidc.user"}[sc]
            if sc in ("jit", "fed", "jit_dup"):
                c.update(email="new.person@example.com", name="Nina New", given_name="Nina", family_name="New",
                         locale="es_MX", roles="Fed Admin, Nope", sis="SIS-NEW", tz="America/Denver")
            if sc == "jit_dup":
                c["sis"] = "SIS-TAKEN"
                c["email"] = ["a@example.com", "a@example.com", "b@example.com"]
            if sc == "fed_sparse":
                c.update(name="Only Name", locale="zz-Weird-Thing")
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
        return self.send(200, {"accessToken": "at-" + nonce, "token_type": "Bearer", "id_token": jwt(c, key, alg, kid)})


if __name__ == "__main__":
    ThreadingHTTPServer(("0.0.0.0", 8080), H).serve_forever()
