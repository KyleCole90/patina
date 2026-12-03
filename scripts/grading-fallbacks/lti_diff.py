"""Gate 1: teacher grades on an LTI 1.3 assignment write the submission's
Lti::Result (update_line_item_result). Usage: RAILS RUST SETUP_JSON"""
import json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "grading-callbacks"))
import gate
from gate import run
_req = gate.request
def request(base, method, path, body, tok, ctype):
    # "P:<id>": the test server's pseudonym login header, not a token
    if tok and tok.startswith("P:"):
        import urllib.request as u
        orig = u.Request
        def R(*a, **k):
            r = orig(*a, **k); r.add_header("X-Canvas-Test-Pseudonym", tok[2:]); r.remove_header("Authorization"); return r
        u.Request = R
        try:
            return _req(base, method, path, body, None, ctype)
        finally:
            u.Request = orig
    return _req(base, method, path, body, tok, ctype)
gate.request = request
import re
_namer = gate.namer
def namer(w):
    # the request's own wall-clock second (graded_at, posted_at) differs per side
    ints, text = _namer(w)
    return ints, lambda t: re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "NOW", text(t))
gate.namer = namer
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
U = "/api/v1/courses/{course}/assignments/{a}/submissions/"
g = lambda grade: {"submission": {"posted_grade": grade}}
cases = [
    ("logged out", "PUT", U + "{us}", g("8"), None),
    ("student grades", "PUT", U + "{us}", g("8"), "stok"),
    ("grade with result", "PUT", U + "{us}", g("8"), "ttok"),
    ("regrade with result", "PUT", U + "{us}", g("6.5"), "ttok"),
    ("same grade", "PUT", U + "{us}", g("6.5"), "ttok"),
    ("grade without result", "PUT", U + "{us2}", g("9"), "ttok"),
    ("clear grade", "PUT", U + "{us2}", g(""), "ttok"),
    ("excuse", "PUT", U + "{us}", {"submission": {"excuse": "1"}}, "ttok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
