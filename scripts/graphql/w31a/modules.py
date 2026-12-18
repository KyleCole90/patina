"""Modules documents: the persisted module queries, context_modules_v2
item pickers, module sequence, peer reviews, students, and reorder."""
CASES = []
exec(open(__file__.replace("modules.py", "roles.py")).read())
M, M2, M3 = str(S["module"]), str(S["module2"]), str(S["module3"])
w = "w"
for n in ("GetModulesQuery", "GetModulesStudentQuery"):
    d = UI(n, "plain")
    roles(n, d, {"courseId": C})
    CASES += [(f"{n}-cursor", d, {"courseId": C, "cursor": "MQ"}, TP), (f"{n}-cursor-bad", d, {"courseId": C, "cursor": "%%"}, TP),
              (f"{n}-locked", d, {"courseId": C}, SP, None, "")]
    bad_ids(n, d, "courseId", {})
for n in ("GetModuleItemsQuery", "GetModuleItemsStudentQuery"):
    d = UI(n, "plain")
    for m in (M, M2, M3):
        roles(f"{n}-{m}", d, {"moduleId": m, "first": 20}, pids=WHO[:3] + WHO[4:5] + WHO[6:])
    CASES += [(f"{n}-first1", d, {"moduleId": M2, "first": 1}, TP), (f"{n}-cursor", d, {"moduleId": M2, "first": 2, "cursor": "Mg"}, TP),
              (f"{n}-nofirst", d, {"moduleId": M2}, SP), (f"{n}-first-huge", d, {"moduleId": M2, "first": 1000}, TP),
              (f"{n}-first0", d, {"moduleId": M2, "first": 0}, TP)]
    bad_ids(n, d, "moduleId", {"first": 5})
d = UI("GetModuleItemTitlesQuery", "plain")
for m in (M, M2, M3):
    roles(f"titles-{m}", d, {"moduleId": m}, pids=WHO[::2])
bad_ids("titles", d, "moduleId", {})
d = UI("GetModuleSequence", "apollo")
for mi in S["module_items"][:2] + S["module2_items"]:
    CASES.append((f"seq-{mi}", d, {"moduleItemId": str(mi)}, SP))
roles("seq", d, {"moduleItemId": str(S["module2_items"][0])})
bad_ids("seq", d, "moduleItemId", {})
d = UI("GetCourseModulesForPeerReviews", "apollo")
roles("peer", d, {"courseId": C})
CASES.append(("peer-cursor", d, {"courseId": C, "cursor": "MQ"}, SP))
bad_ids("peer", d, "courseId", {})
for form in ("apollo", "plain"):
    d = UI("Selective_Release_GetStudentsQuery", form)
    roles(f"srs-{form}", d, {"courseId": C}, pids=WHO[::2])
    CASES += [(f"srs-{form}-cursor", d, {"courseId": C, "cursor": "MQ"}, TP)]
    bad_ids(f"srs-{form}", d, "courseId", {})
    d = UI("CourseAndModulePicker_AssignmentsByCourseIdQuery", form)
    roles(f"picker-{form}", d, {"courseId": C}, pids=WHO[::2])
    CASES.append((f"picker-{form}-course2", d, {"courseId": str(S["course2"])}, TP))
    bad_ids(f"picker-{form}", d, "courseId", {})
for n in ("GetAssignmentsQuery", "GetQuizzesQuery", "GetFilesQuery", "GetPagesQuery", "GetDiscussionsQuery"):
    for form in ("apollo", "plain"):
        d = UI(n, form)
        roles(f"{n}-{form}", d, {"courseId": C}, pids=WHO[::2] if form == "apollo" else WHO[:1] + WHO[2:3])
        CASES += [(f"{n}-{form}-search", d, {"courseId": C, "searchTerm": "w3"}, TP),
                  (f"{n}-{form}-search-none", d, {"courseId": C, "searchTerm": "zzzz"}, TP),
                  (f"{n}-{form}-search-short", d, {"courseId": C, "searchTerm": "w"}, TP),
                  (f"{n}-{form}-after", d, {"courseId": C, "after": "MQ"}, TP)]
        bad_ids(f"{n}-{form}", d, "courseId", {})
d = UI("GetExternalToolsQuery", "apollo")
roles("tools", d, {"courseId": C}, pids=WHO[::2])
CASES.append(("tools-after", d, {"courseId": C, "after": "MQ"}, TP))
for n in ("GetAssignmentGroupsQuery", "GetCourseFolders", "GetCourseTeacherQuery"):
    d = UI(n, "plain")
    roles(n, d, {"courseId": C}, pids=WHO[::2])
    bad_ids(n, d, "courseId", {})
d = UI("getCoursePeopleQuery", "plain")
base = {"courseId": C, "sortField": "name", "sortDirection": "asc", "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc"}
roles("people", d, base)
for f in ("name", "sis_id", "login_id", "total_activity_time", "last_activity_at", "role", "section"):
    CASES.append((f"people-sort-{f}", d, dict(base, sortField=f, sortDirection="desc"), TP))
for f in ("role", "section", "last_activity_at", "bogus"):
    CASES.append((f"people-esort-{f}", d, dict(base, enrollmentsSortField=f), TP))
CASES += [("people-search", d, dict(base, searchTerm="Stud"), TP), ("people-search-short", d, dict(base, searchTerm="S"), TP),
          ("people-roles", d, dict(base, enrollmentRoleIds=["1", "3"]), TP), ("people-badsort", d, dict(base, sortField="height"), TP)]
bad_ids("people", d, "courseId", base)
d = UI("ReorderModuleItems", "plain")
it = [str(x) for x in S["module2_items"]]
CASES += [
    ("reorder", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": it[::-1]}}, TP, w),
    ("reorder-move", d, {"input": {"courseId": C, "moduleId": M, "oldModuleId": M2, "itemIds": [it[0]], "targetPosition": 1}}, TP, w),
    ("reorder-pos-huge", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": [it[1]], "targetPosition": 99}}, TP, w),
    ("reorder-partial", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": it[:2]}}, TP, w),
    ("reorder-foreign", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": ["999999"]}}, TP, w),
    ("reorder-student", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": it[::-1]}}, SP, w),
    ("reorder-ta", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": it[::-1]}}, S["ta_pid"], w),
    ("reorder-badmodule", d, {"input": {"courseId": C, "moduleId": "999999", "itemIds": it}}, TP, w),
    ("reorder-badcourse", d, {"input": {"courseId": str(S["course2"]), "moduleId": M2, "itemIds": it}}, TP, w),
    ("reorder-anon", d, {"input": {"courseId": C, "moduleId": M2, "itemIds": it}}, None, w),
]
