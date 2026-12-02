"""Gate 1: Names and Roles course_index. Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
N = "/api/lti/courses/{course}/names_and_roles"
cases = [
    ("no token", "GET", N, None, None),
    ("expired token", "GET", N, None, "expired"),
    ("gibberish token", "GET", N, None, "gibberish"),
    ("AGS-only scope", "GET", N, None, "ags"),
    ("other account key", "GET", N, None, "acct"),
    ("missing course", "GET", "/api/lti/courses/999999999/names_and_roles", None, "tok"),
    ("public tool", "GET", N, None, "tok"),
    ("anonymous tool", "GET", N, None, "anon"),
    ("limit 2", "GET", N + "?limit=2", None, "tok"),
    ("limit 2 page 2", "GET", N + "?limit=2&page=2", None, "tok"),
    ("limit 99 per_page 1", "GET", N + "?limit=99&per_page=1", None, "tok"),
    ("per_page 3 page 2", "GET", N + "?per_page=3&page=2", None, "tok"),
    ("limit junk", "GET", N + "?limit=abc", None, "tok"),
    ("role filter", "GET", N + "?role=http%3A%2F%2Fpurl.imsglobal.org%2Fvocab%2Flis%2Fv2%2Fmembership%23Learner", None, "tok"),
    ("rlid filter", "GET", N + "?rlid=nope", None, "tok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
