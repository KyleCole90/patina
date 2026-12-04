#!/usr/bin/env python3
"""graphql-d gate 1: SetOverrideScore not found, per side."""
import json, sys, os, base64
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run, rust_const, src
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
R = Run(rails, rust)
Q = rust_const(src("ops_w12_writes.rs"), "DOC_SET_OVERRIDE_SCORE")
OP = "SetOverrideScore"

def case(name, who, mk):
    a, b = S["rails"], S["rust"]
    pa = S[who] if who in S else (a[who] if who else "")
    pb = S[who] if who in S else (b[who] if who else "")
    R.pair(name, (pa, OP, Q, {"input": mk(a)}), (pb, OP, Q, {"input": mk(b)}))

case("missing enrollment", "teacher_pid", lambda s: {"enrollmentId": "999999999", "overrideScore": 50})
case("student sets own", "student_pid", lambda s: {"enrollmentId": str(s["enrollment"]), "overrideScore": 50})
case("outsider", "outsider_pid", lambda s: {"enrollmentId": str(s["enrollment"]), "overrideScore": 50})
case("missing grading period score", "teacher_pid", lambda s: {"enrollmentId": str(s["enrollment"]), "gradingPeriodId": "999999999", "overrideScore": 50})
case("relay enrollment id of another type", "teacher_pid", lambda s: {"enrollmentId": base64.b64encode(f"Course-{s['course']}".encode()).decode(), "overrideScore": 50})
case("junk enrollment id", "teacher_pid", lambda s: {"enrollmentId": "12abc", "overrideScore": 50})
case("empty enrollment id", "teacher_pid", lambda s: {"enrollmentId": "", "overrideScore": 50})
case("junk grading period id", "teacher_pid", lambda s: {"enrollmentId": str(s["enrollment"]), "gradingPeriodId": "x!", "overrideScore": 50})
case("set", "teacher_pid", lambda s: {"enrollmentId": str(s["enrollment"]), "overrideScore": 50})
case("logged out", "", lambda s: {"enrollmentId": str(s["enrollment"]), "overrideScore": 50})
R.done()
