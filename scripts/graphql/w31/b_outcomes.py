"""audit-b outcomes management: group trees, search, alignments, outcome writes."""
exec(open(__file__.replace("b_outcomes.py", "b_common.py")).read())
import re
CASES = []
C, R = str(S["course"]), str(S["root"])
G, SG, AG, ASG = str(S["outcome_group"]), str(S["sub_group"]), str(S["account_group"]), str(S["account_sub_group"])
O, O2, O3 = str(S["outcome"]), str(S["outcome2"]), str(S["outcome3"])
mg = [x for x in DOCS if x["name"] == "LearningOutcomesGroupQuery"]
for i, x in enumerate(mg):
    d = x["apollo_doc"]
    vs = re.findall(r"\$(\w+)\s*:", d.split("{", 1)[0])
    for kind, ctx, root in (("Course", C, G), ("Account", R, AG)):
        v = {"id": ctx, "type": kind}
        if "rootGroupId" in vs:
            v.update(rootGroupId=root, includeGlobalRootGroup=False)
        CASES += sweep(f"group-tree{i}-{kind}", d, v)
        CASES += bad_ids(f"group-tree{i}-{kind}", d, v, "id", kind, AD)
        CASES += [(f"group-tree{i}-{kind}-cursor", d, {**v, ("childGroupsCursor" if "childGroupsCursor" in vs else "parentAccountsCursor"): "MQ"}, AD)]
    CASES += [(f"group-tree{i}-badtype", d, {"id": C, "type": "Nope", **({"rootGroupId": G, "includeGlobalRootGroup": False} if "rootGroupId" in vs else {})}, T)]
    if "includeGlobalRootGroup" in vs:
        CASES += [(f"group-tree{i}-global", d, {"id": C, "type": "Course", "rootGroupId": G, "includeGlobalRootGroup": True}, T)]
gd = UI("GroupDetailWithSearchQuery", "apollo")
v = {"id": SG, "outcomesContextId": C, "outcomesContextType": "Course", "outcomeIsImported": False}
CASES += sweep("group-detail", gd, v)
CASES += bad_ids("group-detail", gd, v, "id", "LearningOutcomeGroup")
CASES += [("group-detail-search", gd, {**v, "searchQuery": "sub"}, T),
          ("group-detail-search-miss", gd, {**v, "searchQuery": "zzz"}, T),
          ("group-detail-cursor", gd, {**v, "outcomesCursor": "MQ"}, T),
          ("group-detail-target", gd, {**v, "targetGroupId": G, "outcomeIsImported": True}, T),
          ("group-detail-acct-ctx", gd, {**v, "id": ASG, "outcomesContextId": R, "outcomesContextType": "Account"}, AD),
          ("group-detail-badctxtype", gd, {**v, "outcomesContextType": "Nope"}, T)]
for f, sg in forms("SearchGroupOutcomesQuery"):
    v = {"id": G, "outcomesContextId": C, "outcomesContextType": "Course"}
    CASES += sweep(f"search-group-{f}", sg, v)
    CASES += [(f"search-group-{f}-q", sg, {**v, "searchQuery": "w31"}, T),
              (f"search-group-{f}-target", sg, {**v, "targetGroupId": SG}, T),
              (f"search-group-{f}-garbage", sg, {**v, "id": "x!"}, T)]
st = UI("GetCourseAlignmentStatsQuery", "apollo")
CASES += sweep("align-stats", st, {"id": C})
CASES += bad_ids("align-stats", st, {"id": C}, "id", "Course")
sa = UI("SearchOutcomeAlignmentsQuery", "apollo")
v = {"id": G, "outcomesContextId": C, "outcomesContextType": "Course"}
CASES += sweep("search-align", sa, v)
CASES += [(f"search-align-filter-{f}", sa, {**v, "searchFilter": f}, T) for f in ("WITH_ALIGNMENTS", "NO_ALIGNMENTS", "bogus")]
CASES += [("search-align-q", sa, {**v, "searchQuery": "w30"}, T)]
m = lambda n: UI(n, "apollo")
writes = [
    ("create-outcome", m("CreateLearningOutcome"), {"input": {"groupId": SG, "title": "w31 new", "description": "<p>d</p>", "displayName": "n"}}),
    ("create-outcome-acct", m("CreateLearningOutcome"), {"input": {"groupId": ASG, "title": "w31 new acct"}}),
    ("create-outcome-notitle", m("CreateLearningOutcome"), {"input": {"groupId": SG, "title": ""}}),
    ("update-outcome", m("UpdateLearningOutcome"), {"input": {"id": O2, "title": "w31 renamed", "description": "x"}}),
    ("update-outcome-missing", m("UpdateLearningOutcome"), {"input": {"id": "999999", "title": "x"}}),
    ("delete-links", m("DeleteOutcomeLinks"), {"input": {"ids": ["999999"]}}),
    ("move-links-missing", m("MoveOutcomeLinks"), {"input": {"outcomeLinkIds": ["999999"], "groupId": G}}),
    ("create-group", m("CreateLearningOutcomeGroup"), {"input": {"id": G, "title": "w31 child", "description": "d"}}),
    ("create-group-acct", m("CreateLearningOutcomeGroup"), {"input": {"id": AG, "title": "w31 acct child"}}),
    ("update-group", m("UpdateLearningOutcomeGroup"), {"input": {"id": SG, "title": "w31 sub renamed"}}),
    ("update-group-move", m("UpdateLearningOutcomeGroup"), {"input": {"id": SG, "parentOutcomeGroupId": G}}),
    ("update-group-root", m("UpdateLearningOutcomeGroup"), {"input": {"id": G, "title": "root renamed"}}),
    ("friendly", m("SetOutcomeFriendlyDescription"), {"input": {"outcomeId": O, "contextId": C, "contextType": "Course", "description": "fd"}}),
    ("friendly-empty", m("SetOutcomeFriendlyDescription"), {"input": {"outcomeId": O, "contextId": C, "contextType": "Course", "description": ""}}),
    ("friendly-badctx", m("SetOutcomeFriendlyDescription"), {"input": {"outcomeId": O, "contextId": C, "contextType": "Nope", "description": "x"}}),
    ("import-outcome", m("ImportOutcomes"), {"input": {"outcomeId": O3, "targetContextId": C, "targetContextType": "Course", "targetGroupId": SG}}),
    ("import-group", m("ImportOutcomes"), {"input": {"groupId": ASG, "targetContextId": C, "targetContextType": "Course"}}),
    ("import-none", m("ImportOutcomes"), {"input": {"targetContextId": C, "targetContextType": "Course"}}),
    ("calc-update", m("SetOutcomeCalculationMethod"), {"contextType": "Course", "contextId": C, "calculationMethod": "highest"}),
    ("calc-bad", m("SetOutcomeCalculationMethod"), {"contextType": "Course", "contextId": C, "calculationMethod": "decaying_average", "calculationInt": 500}),
    ("calc-acct", m("SetOutcomeCalculationMethod"), {"contextType": "Account", "contextId": R, "calculationMethod": "latest"}),
]
for label, d, v in writes:
    for w, pid in [("teacher", T), ("student", ST), ("admin", AD)]:
        CASES.append((f"{label}-{w}", d, v, pid, "w"))
CASES.append(("delete-links-real", m("DeleteOutcomeLinks"), {"input": {"ids": [str(S["outcome_link"])]}}, T, "w"))
CASES.append(("move-links-real", m("MoveOutcomeLinks"), {"input": {"outcomeLinkIds": [str(S["outcome_link"])], "groupId": G}}, T, "w"))
CASES += empties(["GroupDetailWithSearchQuery", "SearchGroupOutcomesQuery", "GetCourseAlignmentStatsQuery", "SearchOutcomeAlignmentsQuery",
                  "CreateLearningOutcome", "ImportOutcomes", "SetOutcomeCalculationMethod"])
