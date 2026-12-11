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
    ("developer_key false", "PUT", E, lambda w: {"developer_key": False}, "jwk"),
    ("developer_key true", "PUT", E, lambda w: {"developer_key": True}, "jwk"),
    ("developer_key string", "PUT", E, lambda w: {"developer_key": "x"}, "jwk"),
    ("developer_key integer", "PUT", E, lambda w: {"developer_key": 5}, "jwk"),
    ("developer_key float", "PUT", E, lambda w: {"developer_key": 1.5}, "jwk"),
    ("developer_key list", "PUT", E, lambda w: {"developer_key": [1]}, "jwk"),
    ("public_jwk false", "PUT", E, body(False), "jwk"),
    ("public_jwk true", "PUT", E, body(True), "jwk"),
    ("public_jwk string", "PUT", E, body("x"), "jwk"),
    ("public_jwk integer", "PUT", E, body(5), "jwk"),
    ("public_jwk float", "PUT", E, body(1.5), "jwk"),
    ("public_jwk list", "PUT", E, body([1]), "jwk"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
