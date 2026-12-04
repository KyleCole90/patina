#!/usr/bin/env python3
"""graphql-d gate 1: PostAssignmentGrades errors, per side."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run, rust_const, src
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
R = Run(rails, rust)
Q = rust_const(src("ops_w12_writes.rs"), "DOC_POST_GRADES")
OP = "PostAssignmentGrades"

def case(name, who, mk):
    a, b = S["rails"], S["rust"]
    pa = S[who] if who in S else (a[who] if who else "")
    pb = S[who] if who in S else (b[who] if who else "")
    R.pair(name, (pa, OP, Q, mk(a)), (pb, OP, Q, mk(b)))

case("missing assignment", "teacher_pid", lambda s: {"assignmentId": "999999999"})
case("student posts", "student_pid", lambda s: {"assignmentId": str(s["a"])})
case("outsider posts", "outsider_pid", lambda s: {"assignmentId": str(s["a"])})
case("moderated unpublished", "teacher_pid", lambda s: {"assignmentId": str(s["m"])})
case("logged out", "", lambda s: {"assignmentId": str(s["a"])})
R.done()
