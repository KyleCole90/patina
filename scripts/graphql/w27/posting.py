"""Gradebook and SpeedGrader post and hide assignment grades."""
from base64 import b64encode
from pathlib import Path

CASES = []
compare_reports = True
aid, uid, section = S["assignment"], S["student_id"], S["section"]
def relay(kind, key):
    return b64encode(f"{kind}-{key}".encode()).decode()
ui = Path("ui/shared/hide-assignment-grades-tray/react/Api.js").read_text()
for action in ("HideAssignmentGrades", "PostAssignmentGrades", "HideAssignmentGradesForSections", "PostAssignmentGradesForSections"):
    key = action[0].lower()+action[1:]
    hide, sections = action.startswith("Hide"), action.endswith("ForSections")
    doc = f"""mutation Change($input: {action}Input!) {{
      change:{key}(input:$input) {{
        __typename errors {{ attribute message }}
        assignment {{ __typename _id id name published }}
        sections {{ __typename _id id name }}
        progress {{ __typename _id id tag state completion message }}
      }}
    }}"""
    base = {"assignmentId": aid, **({"sectionIds":[section]} if sections else {})}
    options = [
        ("basic", {}, ""),
        ("unknown", {"assignmentId":944119}, ""),
        ("bad", {"assignmentId":"!"}, ""),
        ("empty", {"sectionIds":[]}, ""),
        ("absent", {"sectionIds":[944411]}, ""),
        ("duplicate", {"sectionIds":[section,section]}, ""),
        ("relay", {"sectionIds":[relay("Section",section)], "assignmentId":relay("Assignment",aid)}, ""),
        ("moderated", {}, "moderated_grading=true"),
        ("anonymous", {"sectionIds":[section]}, "anonymous_grading=true"),
        ("deleted", {}, "workflow_state='deleted'"),
    ]
    if not hide:
        options.extend([("graded", {"gradedOnly":True}, ""),("all", {"gradedOnly":False}, "")])
    if not sections:
        options.extend([("only",{"onlyStudentIds":[uid]},""), ("skip",{"skipStudentIds":[uid]},""),
                        ("both",{"onlyStudentIds":[],"skipStudentIds":[]},""),("none",{"onlyStudentIds":[]},"")])
    for role in ("teacher_pid","admin_pid","student_pid","outsider_pid","logged_out"):
        for label,changes,pre in options:
            sql = f"UPDATE assignments SET {pre} WHERE id={aid}" if pre else ""
            CASES.append((f"{key}-{label}-{role}",None,doc,{"input":{**base,**changes}},S.get(role),"w",sql))
        if hide:
            query=ui.split("gql`")[2 if sections else 1].split("`")[0]
            CASES.append((f"{key}-ui-{role}",None,query,base,S.get(role),"w"))
