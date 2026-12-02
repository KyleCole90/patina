"""Gate 1: LTI public JWK update (fixture: nrps_setup.rb).
Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
E = "/api/lti/developer_key/update_public_jwk"
K = {"kty": "RSA", "e": "AQAB", "n": "abc123", "kid": "k1", "alg": "RS256", "use": "sig"}
body = lambda jwk: (lambda w: {"developer_key": {"public_jwk": jwk}})
cases = [
    ("no token", "PUT", E, body(K), None),
    ("wrong scope", "PUT", E, body(K), "jwk_anon"),
    ("bad kty", "PUT", E, body({**K, "kty": "EC"}), "jwk"),
    ("missing kid", "PUT", E, body({k: v for k, v in K.items() if k != "kid"}), "jwk"),
    ("set jwk (LTI key)", "PUT", E, body(K), "jwk"),
    ("same jwk again", "PUT", E, body(K), "jwk"),
    ("extra member", "PUT", E, body({**K, "kid": "k2", "x": "&<>"}), "jwk"),
    ("clear jwk (url kept)", "PUT", E, body(None), "jwk"),
    ("empty hash", "PUT", E, body({}), "jwk"),
    ("plain key set", "PUT", E, body(K), "jwk_plain"),
    ("plain key clear", "PUT", E, body(None), "jwk_plain"),
    ("no developer_key", "PUT", E, lambda w: {"x": 1}, "jwk"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
