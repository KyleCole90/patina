import base64
def relay(t, i): return base64.b64encode(f"{t}-{i}".encode()).decode()
F = "ops_w12_outcomes.rs"
T, ST, OUT = S["teacher_pid"], S["student_pid"], S["outsider_pid"]
o, g = O["outcome"], O["group"]
def ids(ty, i):
    return [("legacy", str(i)), ("padded", "0"+str(i)), ("relay", relay(ty, i)), ("wrongtype", relay("User", i)),
            ("notb64", "a"), ("cast", f"{i}abc"), ("missing", "999999"), ("relaymissing", relay(ty, 999999)), ("relayempty", relay(ty, ""))]
CASES = []
for who, pid in (("student", ST), ("outsider", OUT)):
    for k, v in ids("LearningOutcome", o):
        CASES.append((f"update {k} {who}", F, "DOC_UPDATE_OUTCOME", {"input": {"id": v, "title": "W19 outcome"}}, pid))
    for k, v in ids("LearningOutcomeGroup", g):
        CASES.append((f"create {k} {who}", F, "DOC_CREATE_OUTCOME", {"input": {"groupId": v, "title": "x"}}, pid))
        CASES.append((f"creategroup {k} {who}", F, "DOC_CREATE_GROUP", {"input": {"id": v, "title": "x"}}, pid))
for k, v in ids("LearningOutcome", o):
    if k in ("legacy", "padded", "relay", "cast"): continue
    CASES.append((f"update {k} teacher", F, "DOC_UPDATE_OUTCOME", {"input": {"id": v, "title": "W19 outcome"}}, T))
for k, v in ids("LearningOutcomeGroup", g):
    if k in ("legacy", "padded", "relay", "cast"): continue
    CASES.append((f"create {k} teacher", F, "DOC_CREATE_OUTCOME", {"input": {"groupId": v, "title": "x"}}, T))
    CASES.append((f"creategroup {k} teacher", F, "DOC_CREATE_GROUP", {"input": {"id": v, "title": "x"}}, T))
# MoveOutcomeLinks, SetFriendlyDescription, ImportOutcomes: the refusals only
link, root, c = O.get("link", 2533), O["root_group"], S["course"]
for k, v in ids("LearningOutcomeGroup", root):
    for who, pid in (("student", ST), ("outsider", OUT)) + ((("teacher", T),) if k not in ("legacy", "padded", "relay", "cast") else ()):
        CASES.append((f"move {k} {who}", F, "DOC_MOVE_LINKS", {"input": {"groupId": v, "outcomeLinkIds": [str(link)]}}, pid))
for k, v in ids("LearningOutcome", o):
    for who, pid in (("student", ST), ("outsider", OUT), ("teacher", T)):
        base = {"outcomeId": v, "description": "w19", "contextType": "Course", "contextId": str(c)}
        if who == "teacher" and k in ("legacy", "padded", "relay", "cast"): continue
        CASES.append((f"friendly {k} {who}", F, "DOC_SET_FRIENDLY", {"input": base}, pid))
for who, pid in (("student", ST), ("outsider", OUT), ("teacher", T)):
    CASES.append((f"friendly badctx {who}", F, "DOC_SET_FRIENDLY", {"input": {"outcomeId": str(o), "description": "w19", "contextType": "Nope", "contextId": str(c)}}, pid))
    CASES.append((f"friendly noctx {who}", F, "DOC_SET_FRIENDLY", {"input": {"outcomeId": str(o), "description": "w19", "contextType": "Course", "contextId": "999999"}}, pid))
    CASES.append((f"friendly acct outcome {who}", F, "DOC_SET_FRIENDLY", {"input": {"outcomeId": str(O["acct_outcome"]), "description": "w19", "contextType": "Course", "contextId": str(c)}}, pid))
    for label, inp in (("no target", {}), ("type only", {"targetContextType": "Course"}), ("id only", {"targetContextId": str(c)}),
                       ("bad type", {"targetContextType": "Nope", "targetContextId": str(c)}),
                       ("no such target", {"targetContextType": "Course", "targetContextId": "999999"}),
                       ("blank type", {"targetContextType": " ", "targetContextId": str(c)}),
                       ("no source", {"sourceContextType": "Course", "sourceContextId": "999999", "targetContextType": "Course", "targetContextId": str(c)}),
                       ("outcome other", {"outcomeId": "999999", "targetContextType": "Course", "targetContextId": str(c)}),
                       ("outcome notb64", {"outcomeId": "a", "targetContextType": "Course", "targetContextId": str(c)})):
        CASES.append((f"import {label} {who}", F, "DOC_IMPORT_OUTCOMES", {"input": inp}, pid))
