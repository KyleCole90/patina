"""Gate 1 cases for w23 assignments."""
import importlib.util, os
_spec = importlib.util.spec_from_file_location(
    "timeparse_cases",
    os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "timeparse", "cases.py"),
)
_tp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_tp)
Case, JSON_H = _tp.Case, _tp.JSON_H


def writes(s):
    out = []

    def send(name, fields, key=None, who="teach", course="course"):
        path = f"/api/v1/courses/{s[course]}/assignments"
        if key:
            path += f"/{s[key]}"
        out.append(Case(name, path, who, "PUT" if key else "POST", JSON_H,
                        {f"assignment[{k}]": v for k, v in fields.items()}, True))

    for kind in ["assignment", "graded_survey", "draft"]:
        send(kind + " rename", {"name": "Renamed"}, kind)
        send(kind + " dates", {"due_at": "2026-05-10T18:00:00Z"}, kind)
        send(kind + " both", {"name": "Changed", "due_at": "2026-05-10T18:00:00Z"}, kind)
    link = f'<a href="/courses/{s["course"]}/files/{s["ordinary"]}/download">File</a>'
    for key in ["assignment", "draft", "linked"]:
        send("file link " + key, {"description": link}, key)
    for who in ["stu", "other", None]:
        send(f"rename {who}", {"name": "No"}, "assignment", who)
        send(f"create {who}", {"name": "No", "quiz_lti": "1"}, who=who)
    send("disabled quiz", {"name": "Disabled", "quiz_lti": "0"})
    send("disabled invalid", {"name": "Disabled", "quiz_lti": "1", "due_at": "invalid"})
    send("disabled group", {"name": "Disabled", "quiz_lti": "1", "assignment_group_id": "bad", "due_at": "invalid"})
    send("invalid dates", {"name": "Bad", "due_at": "x", "lock_at": "x", "peer_reviews_assign_at": "x"})
    send("update invalid dates", {"due_at": "x", "unlock_at": "bad"}, "plain")
    send("invalid submission type", {"submission_types": "bogus"}, "plain")
    send("nq via url", {"name": "URL", "submission_types": "external_tool", "external_tool_tag_attributes][url": "http://localhost:3000/quizzes_next"}, course="nq")
    send("quiz peer", {"name": "Peer", "quiz_lti": "1", "peer_reviews": "true", "automatic_peer_reviews": "1",
                       "peer_review_count": "3", "anonymous_peer_reviews": "1"}, course="nq")
    send("tool peer", {"name": "Peer", "submission_types": "external_tool", "peer_reviews": "1", "automatic_peer_reviews": "1", "peer_review_count": "3"})
    send("quiz normal", {"name": "Normal", "quiz_lti": "1"}, course="nq")
    send("ignored nq create", {"name": "Plain", "new_quizzes_quiz_type": "ungraded_survey", "new_quizzes_anonymous_submission": "true"})
    send("ignored nq update", {"new_quizzes_quiz_type": "ungraded_survey", "new_quizzes_anonymous_submission": "true"}, "plain")
    for key in [None, "plain"]:
        action = "update" if key else "create"
        for integration in ["turnitin", "vericite"]:
            send(integration + " disabled " + action,
                 {"name": "Plain", integration + "_enabled": "1",
                  integration + "_settings][exclude_quoted": "true"}, key)
        send("processors disabled " + action, {"name": "Plain", "asset_processors][][existing_id": "1234"}, key)
        fields = {"name": "Notes", "submission_types": "student_annotation"}
        send("annotation missing " + action, fields, key)
        for doc in ["doc", "ordinary", "foreign", "bad"]:
            send("annotation " + doc + " " + action, {**fields, "annotatable_attachment_id": s.get(doc, "bogus")}, key)
        send("annotation copy group " + action, {**fields, "annotatable_attachment_id": s["ordinary"], "group_category_id": s["group"]}, key)
        send("annotation group " + action, {**fields, "annotatable_attachment_id": s["doc"], "group_category_id": s["group"]}, key)
    late = {"name": "Late", "submission_types": "online_text_entry", "points_possible": "10"}
    send("late draft", {**late, "due_at": "2026-05-01T18:00:00Z"}, course="late")
    send("late current", {**late, "due_at": "2026-05-09T18:00:00Z", "published": "true"}, course="late")
    send("late missing", {**late, "due_at": "2026-05-01T18:00:00Z", "published": "true"}, course="late")
    send("annotation rename", {"name": "Renamed"}, "annotation")
    send("annotation keep", {"annotatable_attachment_id": s["second"]}, "annotation")
    send("annotation replace", {"submission_types": "student_annotation", "annotatable_attachment_id": s["second"]}, "annotation")
    send("annotation clear", {"submission_types": "online_text_entry"}, "annotation")
    send("annotation invalid group", {"group_category_id": s["group"]}, "annotation")
    send("annotation student", {"submission_types": "student_annotation", "annotatable_attachment_id": s["doc"]}, "plain", "stu")
    send("annotation logged out", {"submission_types": "student_annotation", "annotatable_attachment_id": s["doc"]}, "plain", None)
    return out


def overrides(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    path = f"{base}/{s['parent']}/overrides"
    out = []
    for batch in [False, True]:
        key = "assignment_overrides[]" if batch else "assignment_override"
        for create in [True, False]:
            method = "POST" if create else "PUT"
            url = base + "/overrides" if batch else path if create else f"{path}/{s['override']}"
            form = {f"{key}[due_at]": "2026-05-17T18:00:00Z"}
            if batch:
                form[f"{key}[assignment_id]"] = s["parent"]
                if not create:
                    form[f"{key}[id]"] = s["override"]
            if create:
                form[f"{key}[course_section_id]"] = s["section"]
            else:
                form[f"{key}[student_ids][]"] = s["stu"]
            for who in ["teach", "stu", None]:
                out.append(Case(f"checkpoint {method} batch={batch} {who}", url, who, method, JSON_H, form, True))
    return out


def copies(s):
    base = f"/api/v1/courses/{s['course']}/assignments"
    out = []

    def send(name, action, params, who="teach", source="plain"):
        path = f"{base}/{s.get(source, 999999)}/{action}"
        out.append(Case(name, path, who, "POST", JSON_H, params, True))

    for action, state in [("duplicate", "failed_to_duplicate"),
                          ("retry_alignment_clone", "failed_to_clone_outcome_alignment")]:
        same = {"target_assignment_id": s["same_" + state]}
        cross = {"target_assignment_id": s["cross_" + state], "target_course_id": s["dest"]}
        send(action + " normal", action, {})
        send(action + " local", action, same)
        send(action + " cross", action, cross)
        send(action + " quiz", action, {**same, "result_type": "Quiz"})
        send(action + " missing", action, {"target_assignment_id": "999999"})
        send(action + " missing source", action, {}, source="unknown")
        send(action + " student", action, {"target_assignment_id": s["plain"]}, who="stu")
        send(action + " logged out", action, same, who=None)
    send("alignment source disappeared", "retry_alignment_clone",
         {"target_assignment_id": s["same_failed_to_clone_outcome_alignment"]}, source="unknown")
    send("duplicate linked quiz", "duplicate", {}, source="assignment")
    return out


def parents(s):
    out = []
    base = f"/api/v1/courses/{s['course']}/assignments"
    availability = {"unlock_at": "2026-05-07T18:00:00Z", "lock_at": "2026-05-27T18:00:00Z"}
    due = {"due_at": "2026-05-16T18:00:00Z"}
    replies = {"reply_to_topic_due_at": "2026-05-16T18:00:00Z", "required_replies_due_at": "2026-05-17T18:00:00Z"}
    grading = {"grading_type": "percent"}
    for lod in [False, True]:
        updates = [("availability", availability), ("due", due)]
        if lod:
            updates.extend([("replies", replies), ("plain", replies)])
        else:
            updates.extend([("grading", grading), ("both", {**grading, **availability}), ("points", {"points_possible": "9"})])
        for name, values in updates:
            key = "plain" if name == "plain" else "parent"
            path = f"{base}/{s[key]}" + ("/date_details" if lod else "")
            form = values if lod else {f"assignment[{k}]": v for k, v in values.items()}
            for who in (["teach", "stu", None] if name == "availability" else ["teach"]):
                out.append(Case(f"parent {name} lod={lod} {who}", path, who, "PUT", JSON_H, form, True))
    return out


def pages(s):
    out = []
    for name, course, target in [
        ("quiz new", "nq", "new?quiz_lti=1"),
        ("quiz new type", "nq", "new?quiz_lti=1&submission_types=external_tool"),
        ("quiz edit", "nq", f"{s['editor']}/edit?quiz_lti=1"),
        ("quiz missing", "nq", "999999/edit?quiz_lti=1"),
        ("plain edit", "course", f"{s['plain']}/edit?quiz_lti=1"),
        ("plain missing", "course", "999999/edit?quiz_lti=1"),
        ("borderless missing", "course", "999999/tool_launch"),
        ("assignment menu", "dest", str(s["menu"])),
    ]:
        path = f"/courses/{s[course]}/assignments/{target}"
        for who in ["teach", "stu", None]:
            out.append(Case(f"{name} {who}", path, who, headers={"Accept": "text/html"}))
    for owner in ["shared", "remote", "account", "here"]:
        path = f"/courses/{s['course']}/assignments/{s['rubric_' + owner]}"
        for who in (["teach", "stu", None] if owner == "shared" else ["teach"]):
            out.append(Case(f"rubric page {owner} {who}", path, who, headers={"Accept": "text/html"}))
            out.append(Case(f"rubric data {owner} {who}", path + "/rubric_data", who, headers=JSON_H))
    for key in ["scale", "empty", "unknown", "missing"]:
        path = f"/courses/{s['grading']}/assignments/{s[key]}/edit"
        out.append(Case("standard " + key, path, "teach", headers={"Accept": "text/html"}))
    return out


def all_cases(s):
    return writes(s) + overrides(s) + copies(s) + parents(s)


SETS = {"all": all_cases, "pages": pages, "writes": writes, "overrides": overrides, "copies": copies, "parents": parents}
