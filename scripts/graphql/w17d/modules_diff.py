#!/usr/bin/env python3
"""graphql-d gate 1: GetModuleItemsQuery with content rows deleted outright."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run, rust_const, src
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
R = Run(rails, rust)
Q = rust_const(src("ops_modules.rs"), "DOC_GET_MODULE_ITEMS")
for mod in ("intact", "gone"):
    for who in ("teacher_pid", "student_pid", "outsider_pid"):
        R.same(f"GetModuleItemsQuery {mod} as {who}", S[who], "GetModuleItemsQuery", Q, {"moduleId": str(S[mod])})
T = rust_const(src("ops_modules.rs"), "DOC_GET_MODULE_ITEM_TITLES")
for who in ("teacher_pid", "student_pid"):
    R.same(f"GetModuleItemsQuery missing module as {who}", S[who], "GetModuleItemsQuery", Q, {"moduleId": "999999999"})
    R.same(f"GetModuleItemTitlesQuery missing module as {who}", S[who], "GetModuleItemTitlesQuery", T, {"moduleId": "999999999"})
Q2 = rust_const(src("ops_extra.rs"), "DOC_GET_MODULE_ITEMS")
QS = rust_const(src("ops_batch2.rs"), "DOC_GET_MODULE_ITEMS_STUDENT")
for mod in ("intact", "gone", None):
    mid = str(S[mod]) if mod else "999999999"
    for who in ("teacher_pid", "student_pid"):
        R.same(f"GetModuleItemsQuery (extra doc) {mod or 'missing'} as {who}", S[who], "GetModuleItemsQuery", Q2, {"moduleId": mid})
        R.same(f"GetModuleItemsStudentQuery {mod or 'missing'} as {who}", S[who], "GetModuleItemsStudentQuery", QS, {"moduleId": mid})
R.same("GetModuleItemsQuery logged out", "", "GetModuleItemsQuery", Q, {"moduleId": str(S["gone"])})
R.done()
