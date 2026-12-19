"""w32 graphql-tail: the UI documents the offline dispatcher test still
misses at w32 start (cov.json), each form with empty and populated
variables, as the teacher and the student. Seed: w30/seed.rb."""
CASES = []
C, M, MI, O = str(S["course"]), str(S["module"]), [str(i) for i in S["module_items"]], str(S["outcome"])
t, st = S["teacher_pid"], S["student_pid"]
VARS = {
    "GetCourseAssignmentGroupsLocal": {"courseId": C},
    "GetCourseModulesDeprecatedLocal": {"courseId": C},
    "CreateGroupCategory": {"name": "w32", "contextId": C, "contextType": "Course"},
    "GetModuleSequence": {"moduleItemId": MI[1]},
    "GroupsQuery": {"collection": "accountGroups"},
    "LoadedGroupsQuery": {},
    "ContextGroupsLoadedQuery": {},
    "GetRubricOutcome": {"learningOutcomeId": O},
    "GetModuleItemsQuery": {"moduleId": M},
    "GetModuleItemsStudentQuery": {"moduleId": M},
}
FORMS = [("GetCourseAssignmentGroupsLocal", "plain"), ("GetCourseAssignmentGroupsLocal", "apollo"),
         ("GetCourseModulesDeprecatedLocal", "plain"), ("GetCourseModulesDeprecatedLocal", "apollo"),
         ("CreateGroupCategory", "apollo"), ("GetModuleSequence", "plain"), ("GetModuleSequence", "apollo"),
         ("GroupsQuery", "plain"), ("GroupsQuery", "apollo"), ("LoadedGroupsQuery", "plain"),
         ("LoadedGroupsQuery", "apollo"), ("ContextGroupsLoadedQuery", "plain"), ("ContextGroupsLoadedQuery", "apollo"),
         ("GetRubricOutcome", "plain"), ("GetRubricOutcome", "apollo"), ("GetModuleItemsQuery", "apollo"),
         ("GetModuleItemsStudentQuery", "apollo")]
for n, f in FORMS:
    d = UI(n, f)
    CASES.append((f"{n}-{f}-empty", d, {}, t))
    CASES.append((f"{n}-{f}-teacher", d, VARS[n], t))
    CASES.append((f"{n}-{f}-student", d, VARS[n], st))
# the sequence from each end of the module, and an item that is not there
d = UI("GetModuleSequence", "apollo")
CASES += [("seq-first", d, {"moduleItemId": MI[0]}, t), ("seq-last", d, {"moduleItemId": MI[-1]}, t),
          ("seq-missing", d, {"moduleItemId": "999999"}, t), ("seq-outsider", d, {"moduleItemId": MI[1]}, S["outsider_pid"]),
          ("seq-anon", d, {"moduleItemId": MI[1]}, None)]
d = UI("GetRubricOutcome", "plain")
CASES += [("ro-missing", d, {"learningOutcomeId": "999999"}, t), ("ro-outsider", d, {"learningOutcomeId": O}, S["outsider_pid"]),
          ("ro-admin", d, {"learningOutcomeId": O}, S["admin_pid"])]
