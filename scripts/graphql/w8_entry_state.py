#!/usr/bin/env python3
"""Gate 1 for wave 8 entry read-state mutations (twin fixtures from
graphql-discussions/setup_mut.rb). Reuses that dir's request/diff helpers."""
import importlib.util
import json
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
src = os.path.join(here, "..", "graphql-discussions", "http_diff_mut.py")
code = open(src).read().split("\ncases = [")[0]
mod = {"__name__": "w8", "__file__": src}
exec(compile(code, src, "exec"), mod)
run_case = mod["run_case"]

RS = "UpdateDiscussionEntriesReadState"
EP = "UpdateDiscussionEntryParticipant"
cases = [
    ("RS:student:read_apollo", "student", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": True}),
    ("RS:student:unread_plain", "student", RS, RS + "_plain", lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": False}),
    ("RS:student:unread_again", "student", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": False}),
    ("RS:student:read_int_id", "student", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [e["e1_id"]], "read": True}),
    ("RS:teacher:read_author", "teacher", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e2_id"])], "read": True}),
    ("RS:outsider:refused", "outsider", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e1_id"])], "read": True}),
    ("RS:student:deleted_entry", "student", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e_del_id"])], "read": True}),
    ("RS:student:two_ids", "student", RS, RS + "_apollo", lambda e: {"discussionEntryIds": [str(e["e1_id"]), str(e["e2_id"])], "read": True}),
    ("EP:student:read_forced", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e2_id"]), "read": True, "forcedReadState": True, "rating": None, "reportType": None}),
    ("EP:student:read_again", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e2_id"]), "read": True}),
    ("EP:student:unread_plain", "student", EP, EP + "_plain", lambda e: {"discussionEntryId": str(e["e2_id"]), "read": False}),
    ("EP:student:noop", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e2_id"])}),
    ("EP:teacher:read_flat", "teacher", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e_flat_id"]), "read": True}),
    ("EP:student:flat_creates_participant", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e_flat_id"]), "read": True}),
    ("RS:student:flat_unread", "student", RS, RS + "_plain", lambda e: {"discussionEntryIds": [str(e["e_flat_id"])], "read": False}),
    ("EP:student:deleted_entry", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e_del_id"]), "read": True}),
    ("EP:outsider:refused", "outsider", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e1_id"]), "read": True}),
    ("EP:student:like", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e1_id"]), "rating": "liked"}),
    ("EP:student:like_again", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e1_id"]), "rating": "liked"}),
    ("EP:student:unlike_plain", "student", EP, EP + "_plain", lambda e: {"discussionEntryId": str(e["e1_id"]), "rating": "not_liked"}),
    ("EP:teacher:read_and_like", "teacher", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e2_id"]), "read": False, "rating": "liked", "forcedReadState": True}),
    ("EP:student:like_flat_no_view", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e_flat_id"]), "rating": "liked"}),
    ("EP:outsider:like_refused", "outsider", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e1_id"]), "rating": "liked"}),
    ("EP:student:report_fallback", "student", EP, EP + "_apollo", lambda e: {"discussionEntryId": str(e["e1_id"]), "reportType": "other"}),
]
ok = bad = 0
for label, who, op, dk, vfn in cases:
    probs = run_case(label, who, op, dk, vfn)
    if probs:
        bad += 1
        print(f"DIFF {label}")
        for p in probs:
            print(f"  {p}")
    else:
        ok += 1
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
