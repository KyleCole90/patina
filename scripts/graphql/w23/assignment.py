"""CreateAssignment / UpdateAssignment nested in discussion mutations."""
from copy import deepcopy
from runpy import run_path

dates = run_path("dates.py", init_globals={"S": S})
edits = run_path("edits.py", init_globals={"S": S})
relay = edits["relay"]
CASES = []


def pair(label, assignment, *, top=None, omit=(), sql=""):
    for i, name in enumerate(("create", "convert", "update")):
        if i == 2:
            v = dates["v"]("g1")
        else:
            v = deepcopy(dates["CASES"][i][3])
        v["assignment"].update(assignment)
        for key in omit:
            v.pop(key, None)
        v.update(top or {})
        CASES.append((label + "-" + name, dates["file"], dates["create" if not i else "update"],
                      v, S["teacher_pid"], "w", sql))


pair("missing-category-key", {}, omit=("groupCategoryId",))
pair("non-numeric-category", {}, top={"groupCategoryId": "oops"})
pair("category-missing", {}, top={"groupCategoryId": "99999999"})
pair("nested-category", {"groupCategoryId": "99999999"})
pair("category-mismatch", {"groupCategoryId": "1234"}, top={"groupCategoryId": "99999999"})
pair("suppressed", {"suppressAssignment": True})
pair("deprecated", {"intraReviews": True, "abGuid": ["unused"]})
pair("sis", {}, sql=f"UPDATE assignments SET sis_source_id='w23' WHERE id={S['g1_asg']}")
pair("assignment-group-invalid", {"assignmentGroupId": "bad!"})
pair("assignment-group-type", {"assignmentGroupId": relay("Course", "course")})
pair("assignment-group-null", {"assignmentGroupId": None})
pair("assignment-group-relay", {"assignmentGroupId": relay("AssignmentGroup", "group")})
pair("assignment-override-invalid", {"assignmentOverrides": [{"id": "bad!"}]})
pair("assignment-override-type", {"assignmentOverrides": [{"studentIds": [relay("Course", "course")]}]})
pair("assignment-override-null", {"assignmentOverrides": [None]})
pair("assignment-student-null", {"assignmentOverrides": [{"studentIds": [None]}]})
pair("assignment-empty-flag", {"setAssignment": False})
pair("assignment-flag", {"forCheckpoints": True})
pair("asset-nil", {"assetProcessors": None})


for label, changes in [("dates", dates["future"]), ("visibility", {"onlyVisibleToOverrides": True}),
                       ("no-overrides", {"assignmentOverrides": []})]:
    mutation = dates["v"]("g1", asg=dict(changes, setAssignment=False))
    CASES.append(("remove-" + label, dates["file"], dates["update"], mutation, S["teacher_pid"], "w"))
