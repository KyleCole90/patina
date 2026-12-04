#!/usr/bin/env python3
"""graphql-d gate 1: prefs YAML shapes, grading standard data, site_admin."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run, rust_const, src, post
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
R = Run(rails, rust)
SPLIT = rust_const(src("ops_wave7.rs"), "DOC_SPLITSCREEN_APOLLO")
TAB = rust_const(src("ops_wave6.rs"), "DOC_UPDATE_LEARNER_DASHBOARD_TAB_APOLLO")
GA = open(src("ops_reads/get_assignments.graphql")).read()
for k in ("nil", "bad", "plain"):
    a, b = S["rails"][k], S["rust"][k]
    sub = lambda s: [(f'"{s["uid"]}"', '"<uid>"')]
    v = {"discussionsSplitscreenView": True}
    R.pair(f"splitscreen prefs {k}", (a["pid"], "UpdateUserDiscussionsSplitscreenView", SPLIT, v),
           (b["pid"], "UpdateUserDiscussionsSplitscreenView", SPLIT, v), sub(a), sub(b))
    v = {"tab": "courses"}
    R.pair(f"learner tab prefs {k}", (a["pid"], "UpdateLearnerDashboardTabSelection", TAB, v),
           (b["pid"], "UpdateLearnerDashboardTabSelection", TAB, v), sub(a), sub(b))
for shape, course in S["gs"].items():
    v = {"courseID": str(course), "studentId": str(S["student"])}
    for who in ("student_pid", "teacher_pid", "outsider_pid"):
        R.same(f"GetAssignments grading standard {shape} as {who}", S[who], "GetAssignments", GA, v)
R.same("GetAssignments logged out", "", "GetAssignments", GA, {"courseID": str(S["gs"]["v2"]), "studentId": str(S["student"])})
R.done()
