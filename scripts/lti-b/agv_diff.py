"""Gate 1 (lti-b): AGS line item create/update with params the model
rejects (RecordInvalid) or casts. Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
L = "/api/lti/courses/{course}/line_items"
cases = [
    ("create blank label", "POST", L, {"scoreMaximum": 10, "label": ""}, "tok"),
    ("create no label", "POST", L, {"scoreMaximum": 10}, "tok"),
    ("create no scoreMaximum", "POST", L, {"label": "x"}, "tok"),
    ("create null scoreMaximum", "POST", L, {"label": "x", "scoreMaximum": None}, "tok"),
    ("create text scoreMaximum", "POST", L, {"label": "x", "scoreMaximum": "abc"}, "tok"),
    ("create blank label and score", "POST", L, {"label": " ", "scoreMaximum": ""}, "tok"),
    ("create neither", "POST", L, {"tag": "t"}, "tok"),
    ("create comma scoreMaximum", "POST", L, {"label": "x", "scoreMaximum": "1,5"}, "tok"),
    ("create valid (control)", "POST", L, {"label": "ok", "scoreMaximum": "7.5"}, "tok"),
    ("update blank label", "PUT", L + "/{extra}", {"label": ""}, "tok"),
    ("update text scoreMaximum", "PUT", L + "/{extra}", {"scoreMaximum": "ten"}, "tok"),
    ("update null scoreMaximum", "PUT", L + "/{extra}", {"scoreMaximum": None}, "tok"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)
