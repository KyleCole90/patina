"""Fake Amazon SNS Query API for w25-auth-ldap gate 1. The token picks the
behavior; every request is logged (action, params) to /tmp/sns.log."""
import http.server
import urllib.parse

ARN = "arn:aws:sns:us-east-1:123456789012:endpoint/GCM/app/"
XMLNS = 'xmlns="http://sns.amazonaws.com/doc/2010-03-31/"'


def error(code, message, status=400):
    body = f'<ErrorResponse {XMLNS}><Error><Type>Sender</Type><Code>{code}</Code><Message>{message}</Message></Error><RequestId>r</RequestId></ErrorResponse>'
    return status, body


def dup(arn):
    return error("InvalidParameter", f"Invalid parameter: Token Reason: Endpoint {arn} already exists with the same Token, but different attributes.")


CREATES = {}


def create(p):
    tok = p.get("Token", "")
    kind = tok.split("-")[0]
    CREATES[tok] = CREATES.get(tok, 0) + 1
    # a stale endpoint the first time, gone when reassigned; the retry
    # creates a fresh one
    if kind == "flap" and CREATES[tok] % 2 == 1:
        return dup(ARN + "flap")
    if kind == "dup":
        return dup(ARN + "existing")
    if kind == "gone":
        return dup(ARN + "gone")
    if kind == "err":
        return error("InternalError", "boom", 500)
    if kind == "nocode":
        return 403, ""
    if kind == "blankmsg":
        return error("Throttling", "", 400)
    if kind == "param":
        return error("InvalidParameter", "Invalid parameter: Token")
    if kind == "noarn":
        return 200, f"<CreatePlatformEndpointResponse {XMLNS}><CreatePlatformEndpointResult></CreatePlatformEndpointResult></CreatePlatformEndpointResponse>"
    return 200, f"<CreatePlatformEndpointResponse {XMLNS}><CreatePlatformEndpointResult><EndpointArn>{ARN}{tok}</EndpointArn></CreatePlatformEndpointResult></CreatePlatformEndpointResponse>"


def set_attrs(p):
    if p.get("EndpointArn", "").endswith(("/gone", "/flap")):
        return error("NotFound", "Endpoint does not exist", 404)
    return 200, f"<SetEndpointAttributesResponse {XMLNS}><ResponseMetadata><RequestId>r</RequestId></ResponseMetadata></SetEndpointAttributesResponse>"


def get_attrs(p):
    arn = p.get("EndpointArn", "")
    if arn.endswith("/missing"):
        return error("NotFound", "Endpoint does not exist", 404)
    if arn.endswith("/err"):
        return error("InternalError", "boom", 500)
    # ".../own-<global token id>" belongs to that token
    data = arn.split("/own-")[1] if "/own-" in arn else "99999"
    entries = f"<entry><key>CustomUserData</key><value>{data}</value></entry><entry><key>Enabled</key><value>true</value></entry>"
    return 200, f"<GetEndpointAttributesResponse {XMLNS}><GetEndpointAttributesResult><Attributes>{entries}</Attributes></GetEndpointAttributesResult></GetEndpointAttributesResponse>"


def delete(p):
    return 200, f"<DeleteEndpointResponse {XMLNS}><ResponseMetadata><RequestId>r</RequestId></ResponseMetadata></DeleteEndpointResponse>"


ACTIONS = {"CreatePlatformEndpoint": create, "SetEndpointAttributes": set_attrs,
           "GetEndpointAttributes": get_attrs, "DeleteEndpoint": delete}


class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        p = dict(urllib.parse.parse_qsl(self.rfile.read(n).decode(), keep_blank_values=True))
        signed = "Credential=" in self.headers.get("Authorization", "")
        with open("/tmp/sns.log", "a") as f:
            f.write(f"{p.get('Action')} signed={signed} {sorted(p.items())}\n")
        status, body = ACTIONS.get(p.get("Action"), lambda p: error("InvalidAction", "nope"))(p)
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/xml")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer(("0.0.0.0", 8000), H).serve_forever()
